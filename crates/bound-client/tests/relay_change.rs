//! An owner changes their relay, and people follow whatever a clock says.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use bound_client::*;
use bound_domain::*;
use common::{owners::*, *};

const START: u64 = 1_000_000;
const YEAR: u64 = 365 * 24 * 60 * 60;
const FIRST: Option<&str> = Some("https://first.example");
const SECOND: Option<&str> = Some("https://second.example");
const THIRD: Option<&str> = Some("https://third.example");

/// Ana's phone and Mac use the first relay, and both have Sam.
fn friends() -> (Vec<Owned>, Owned) {
    friends_with(&[1, 4])
}
fn friends_with(anas: &[u8]) -> (Vec<Owned>, Owned) {
    let mut log = log_of(anas, 0);
    change_relay(&mut log, 1, FIRST);
    let mut ana = Owned::all(anas, &log, "Ana");
    let mut sam = Owned::all(&[11], &log_of(&[11], 50), "Sam").remove(0);
    meet(&mut ana[0], &mut sam, START);
    (1..ana.len()).for_each(|other| exchange(&mut ana, 0, other, START));
    (ana, sam)
}
fn change_relay(log: &mut IdentityLog, by: u8, relay: Option<&str>) {
    let secrets = Owned::new(by, log).keeper().secrets;
    let sealed_relay = relay.map(|relay| seal_relay(secrets.last().unwrap(), relay.as_bytes(), &mut rng()).unwrap());
    append(log, Change::SetRelay { sealed_relay }, &[by]);
}
/// This device changes the relay. The others don't know yet.
fn move_to(device: &mut Owned, relay: Option<&str>, now: u64) {
    let mut log = device.log.clone();
    change_relay(&mut log, device.key, relay);
    device.learn(&log);
    device.change(now, |_| Ok(()));
}
/// The device writes to somebody, by its own clock.
fn write(from: &mut Owned, to: &Owned, now: u64) -> Vec<u8> {
    let person = to.log.id();
    from.change(now, |_| Ok(()));
    let mut people = from.people();
    let note = people.write_note((person, id(to.key)), &from.store.person_prekeys(person).unwrap(), now, &mut rng()).unwrap();
    people.save_with(&mut from.store, Some(&note.exchanged), &mut rng()).unwrap();
    note.signed
}
fn read(to: &mut Owned, from: &Owned, signed: &[u8]) {
    let mut people = to.people();
    let last = to.store.last_notes(from.log.id()).unwrap();
    if let Some(heard) = people.hear_from_relay(from.log.id(), signed, &last, START, &mut rng()).unwrap() {
        people.save_with(&mut to.store, Some(&heard), &mut rng()).unwrap();
    }
}
/// Where this device leaves files for somebody.
fn relay_of(person: &Owned, at: &Owned) -> Option<String> {
    at.details(person.log.id()).unwrap().their_drop.relay
}
fn assert_at(ana: &Owned, sam: &Owned, relay: Option<&str>) {
    assert_eq!(relay_of(ana, sam).as_deref(), relay);
    // Sam's drop there is one that Ana's devices look at.
    let seed = sam.details(ana.log.id()).unwrap().their_drop.seed;
    assert!(ana.details(sam.log.id()).unwrap().drops.iter().any(|drop| drop.seed == seed));
}
/// Whether a device of one is recognized by the other from what it advertises.
fn is_recognized(one: &Owned, by: &Owned) -> bool {
    let made = one.details(by.log.id()).unwrap().nearby;
    let known = by.details(one.log.id()).unwrap().their_nearby;
    made.iter().any(|made| known.iter().any(|known| known.key == made.key.key))
}

#[test]
fn one_note_is_enough_although_another_devices_clock_was_ahead() {
    for relay in [SECOND, None] {
        let (mut ana, mut sam) = friends();
        let from_the_future = write(&mut ana[1], &sam, START + YEAR);
        read(&mut sam, &ana[1], &from_the_future);
        assert_at(&ana[1], &sam, FIRST);

        move_to(&mut ana[0], relay, START + 10);
        let note = write(&mut ana[0], &sam, START + 20);
        read(&mut sam, &ana[0], &note);
        assert_at(&ana[0], &sam, relay);
        // The Mac wrote this before it heard of the change, and Sam reads it only now.
        let late = write(&mut ana[1], &sam, START + YEAR + 1);
        read(&mut sam, &ana[1], &late);
        assert_at(&ana[0], &sam, relay);
    }
}

#[test]
fn the_last_of_two_changes_counts_in_whatever_order_the_notes_arrive() {
    for relay in [THIRD, None, FIRST] {
        for order in [[0, 1], [1, 0]] {
            let (mut ana, mut sam) = friends();
            let first_drops = ana[0].people().reachable()[&sam.log.id()].drops();
            // The device that made the first change has the clock that's ahead.
            move_to(&mut ana[1], SECOND, START + YEAR);
            let one = write(&mut ana[1], &sam, START + YEAR);
            let log = ana[1].log.clone();
            ana[0].learn(&log);
            exchange(&mut ana, 0, 1, START + 10);
            move_to(&mut ana[0], relay, START + 20);
            let other = write(&mut ana[0], &sam, START + 30);

            // Sam only knows the first drop, so the notes at every relay have to be left there.
            let drops = ana[0].people().reachable()[&sam.log.id()].drops();
            assert!(first_drops.iter().all(|drop| drops.contains(drop)));
            assert!(is_recognized(&ana[0], &sam) && is_recognized(&sam, &ana[0]));
            for note in order {
                let (from, signed) = [(&ana[1], &one), (&ana[0], &other)][note];
                read(&mut sam, from, signed);
            }
            assert_at(&ana[0], &sam, relay);
        }
    }
}

/// Both devices changed the relay, so the owner chose one version of the log with the recovery key.
#[test]
fn everybody_agrees_after_two_devices_changed_it_apart() {
    for (relays, keep) in [([SECOND, THIRD], 0), ([SECOND, THIRD], 1), ([None, THIRD], 0)] {
        for heard_before in [true, false] {
            let (mut ana, mut sam) = friends();
            move_to(&mut ana[0], relays[0], START + 10);
            move_to(&mut ana[1], relays[1], START + YEAR);
            let (mac_then, early) = (ana[1].clone(), write(&mut ana[1], &sam, START + YEAR));
            if heard_before {
                read(&mut sam, &mac_then, &early);
                assert_at(&ana[1], &sam, relays[1]);
            }
            let recovery = NewIdentity::new(&device(1), &name("First"), 100, &mut Counting(0)).unwrap().recovery;
            let settled = bound_client::settle(&ana[keep].log, &ana[1 - keep].log, &recovery).unwrap();
            ana.iter_mut().for_each(|device| device.learn(&settled));
            exchange(&mut ana, 0, 1, START + 20);
            let note = write(&mut ana[0], &sam, START + 30);
            read(&mut sam, &ana[0], &note);
            assert_at(&ana[0], &sam, relays[keep]);
            read(&mut sam, &mac_then, &early);
            assert_at(&ana[0], &sam, relays[keep]);
            let note = write(&mut ana[1], &sam, START + YEAR + 1);
            read(&mut sam, &ana[1], &note);
            let answer = write(&mut sam, &ana[0], START + 40);
            read(&mut ana[0], &sam, &answer);
            exchange(&mut ana, 0, 1, START + 50);
            for device in &ana {
                assert_at(device, &sam, relays[keep]);
                assert!(is_recognized(device, &sam) && is_recognized(&sam, device));
            }
        }
    }
}

/// Sam has a key that the phone and the iPad agreed on. The Mac made one of its own, with a lower number, and
/// changed so much else that its version of the list wins.
#[test]
fn the_key_that_stays_is_newer_than_any_a_person_may_have() {
    let (mut ana, mut sam) = friends_with(&[1, 4, 7]);
    let person = sam.log.id();
    move_to(&mut ana[0], SECOND, START + 10);
    let log = ana[0].log.clone();
    ana.iter_mut().for_each(|device| device.learn(&log));
    exchange(&mut ana, 0, 2, START + 20);
    let note = write(&mut ana[0], &sam, START + YEAR);
    read(&mut sam, &ana[0], &note);
    for text in ["One", "Two", "Three", "Four"] {
        ana[1].change(START + 20, |people| people.rename(person, Some(name(text)), START + 20, &mut rng()));
    }
    let number = |device: &Owned| device.details(person).unwrap().nearby.last().unwrap().key.number;
    assert!(number(&ana[1]) < number(&ana[0]));

    exchange(&mut ana, 0, 1, START + 30);
    assert_eq!(ana[0].names(), ["Four"]);
    let note = write(&mut ana[1], &sam, START + 40);
    read(&mut sam, &ana[1], &note);
    let known = sam.details(ana[0].log.id()).unwrap().their_nearby;
    for device in &ana[..2] {
        assert_eq!(known.last(), Some(&device.details(person).unwrap().nearby.last().unwrap().key));
    }
}

#[test]
fn a_change_makes_one_new_key_and_keeps_the_drop() {
    let (mut ana, mut sam) = friends();
    let person = sam.log.id();
    let before = ana[0].details(person).unwrap();
    move_to(&mut ana[0], SECOND, START + 10);
    let after = ana[0].details(person).unwrap();
    for now in [START + 11, START + 12] {
        ana[0].change(now, |_| Ok(()));
    }
    assert_eq!(ana[0].details(person).unwrap(), after, "only once");
    assert_eq!((&after.drops, after.nearby.len()), (&before.drops, 2));
    assert_eq!(after.nearby[0], before.nearby[0]);

    // They don't meet online, but still nearby. Once Sam has the new key, the old one goes.
    assert!(is_recognized(&ana[0], &sam) && is_recognized(&sam, &ana[0]));
    let note = write(&mut ana[0], &sam, START + 20);
    read(&mut sam, &ana[0], &note);
    let answer = write(&mut sam, &ana[0], START + 30);
    read(&mut ana[0], &sam, &answer);
    ana[0].change(START + 40, |_| Ok(()));
    assert_eq!(ana[0].details(person).unwrap().nearby.len(), 1);
    assert!(is_recognized(&ana[0], &sam));
}

#[test]
fn the_first_key_goes_with_the_relay_in_use() {
    let (ana, sam) = friends();
    let made = ana[0].details(sam.log.id()).unwrap().nearby;
    assert_eq!((made.len(), made[0].key.number), (1, Number::first_since_relay(&ana[0].log)));
}
