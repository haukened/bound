//! Whole sessions in which two people add each other, over connections that split, drop and lie.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::{Arc, Mutex};

use bound_client::{store_tests::MemoryStore, *};
use bound_domain::*;
use common::{owners::*, *};

/// Each has two devices, and it's the second that adds.
const ANA: [u8; 2] = [1, 4];
const SAM: [u8; 2] = [11, 14];

fn ana() -> Owned {
    Owned::all(&ANA, &log_of(&ANA, 0), "Ana").remove(1)
}
fn sam() -> Owned {
    Owned::all(&SAM, &log_of(&SAM, 50), "Sam").remove(1)
}
fn world(with_digits: bool) -> World {
    World::new(ana(), sam(), with_digits)
}
/// Says who Ana's device claims to be, and how it signs.
fn liar(log: &IdentityLog, claims: u8, sign: SignWith) -> Owned {
    let mut liar = Owned::new(claims, log);
    liar.sign = sign;
    liar.change(0, |people| people.set_own_name(name("Ana")));
    liar
}

#[test]
fn two_people_add_each_other() {
    for with_digits in [false, true] {
        let mut world = world(with_digits);
        world.connect();
        world.run();
        world.assert_added();
        for (side, other) in [(0, "Sam"), (1, "Ana")] {
            let seen = &world.seen[side];
            let expected = [&format!("ask {other}"), "save", "finished"];
            let without: Vec<_> = seen.iter().filter(|seen| *seen != "hide" && !seen.starts_with("wait")).collect();
            assert_eq!(without, expected, "{seen:?}");
        }
        assert!(world.seen.iter().flatten().any(|seen| seen.starts_with("wait")), "someone was second");

        // Everything that Sam's devices need is there, and Ana can open whatever they use.
        let [ana, sam] = &world.owned;
        let (ana_id, sam_id) = (ana.log.id(), sam.log.id());
        let details = sam.details(ana_id).unwrap();
        assert_eq!((details.name.as_str(), details.their_fallbacks.len()), ("Ana", 1));
        let people = ana.people();
        let fallback = Prekey(details.their_fallbacks[0].fallback.key.clone());
        let sealed = ana.store.person_prekey(sam_id, fallback.id()).unwrap().unwrap();
        assert_eq!(people.open_prekey(sam_id, &sealed).unwrap().public().unwrap(), fallback);
        assert_eq!(sealed.sender, None);
        assert!(people.open_prekey(ana_id, &sealed).is_err(), "for somebody else");
        assert_eq!((people.notes_sent(&sam_id), ana.store.last_notes(sam_id).unwrap()[0].number), (1, 1));
    }
}

#[test]
fn bytes_can_arrive_in_any_pieces() {
    for with_digits in [false, true] {
        let mut world = world(with_digits);
        world.connect();
        while world.deliver_one(7) {}
        world.assert_added();
    }
}

/// The connection drops after every possible number of messages: once, for good, or again and again.
#[test]
fn a_dropped_connection_changes_nothing() {
    for with_digits in [false, true] {
        let mut reached_the_end = false;
        for messages in 1.. {
            let mut world = world(with_digits);
            let first = world.connect();
            world.deliver(messages);
            if world.both_finished() {
                reached_the_end = true;
                break;
            }
            world.drop_connection(first);
            world.connect();
            world.run();
            world.assert_added();
        }
        assert!(reached_the_end);

        let mut world = world(with_digits);
        for messages in 1..40 {
            let id = world.connect();
            world.deliver(messages);
            if world.both_finished() {
                break;
            }
            world.drop_connection(id);
        }
        world.assert_added();
    }
}

#[test]
fn a_session_that_stops_leaves_nothing_until_both_agreed() {
    let mut halves = 0;
    for with_digits in [false, true] {
        for messages in 1.. {
            let mut world = world(with_digits);
            let id = world.connect();
            world.deliver(messages);
            if world.both_finished() {
                break;
            }
            world.drop_connection(id);
            for side in [0, 1] {
                let steps = world.sessions[side].tick(at(400));
                world.carry_out(side, steps);
            }
            let have = world.have_each_other();
            let asked = world.seen.each_ref().map(|seen| seen.iter().any(|seen| seen.starts_with("ask")));
            for side in [0, 1] {
                let last = world.seen[side].last().unwrap();
                if have[side] {
                    assert_eq!(asked, [true, true]);
                    assert!(last == "Unfinished" || last == "finished", "{last}");
                } else {
                    let only_heard = with_digits && asked == [false, false] && last == "AnotherAnswered";
                    assert!(last == "Expired" || only_heard, "{last}");
                    assert!(world.owned[side].people().everybody().get(&world.owned[1 - side].log.id()).is_none());
                }
            }
            // Adding again repairs it if only one has the other.
            if have[0] != have[1] {
                halves += 1;
                let [mut ana, mut sam] = world.owned;
                meet(&mut ana, &mut sam, 300);
            }
        }
    }
    assert!(halves > 0, "never tested");
}

/// Whoever leaves, or gets something that makes no sense, hears whether the other person is saved.
#[test]
fn leaving_never_hides_that_somebody_was_added() {
    let mut late = 0;
    for side in [0, 1] {
        for messages in 1.. {
            let mut world = world(false);
            world.connect();
            world.deliver(messages);
            if world.both_finished() {
                break;
            }
            let steps = world.sessions[side].cancel();
            world.carry_out(side, steps);
            world.run();
            let have = world.have_each_other();
            for side in [0, 1] {
                // The other may not even know yet that somebody was there.
                let last = world.seen[side].last().map_or("nothing", String::as_str);
                let is_added = last == "Unfinished" || last == "finished";
                assert_eq!(have[side], is_added, "{last} after {messages} messages");
            }
            late += usize::from(have[side]);
        }
    }
    assert!(late > 0, "never tested");
}

#[test]
fn nobody_is_kept_unless_both_agree() {
    for with_digits in [false, true] {
        for side in [0, 1] {
            for (user, ours, theirs) in
                [(User::SaysNo, "Cancelled", "Declined"), (User::IsNotThem, "Cancelled", "Declined"), (User::IsAway, "Expired", "Failed")]
            {
                let mut world = world(with_digits);
                world.users[side] = user;
                world.connect();
                world.run();
                let steps = world.sessions[side].tick(at(400));
                world.carry_out(side, steps);
                world.run();
                assert_eq!((world.seen[side].last().unwrap().as_str(), world.seen[1 - side].last().unwrap().as_str()), (ours, theirs));
                world.assert_nothing_kept();
            }
        }
    }
}

#[test]
fn nobody_can_add_themselves() {
    let mut anas = Owned::all(&ANA, &log_of(&ANA, 0), "Ana");
    let (mac, phone) = (anas.remove(1), anas.remove(0));
    let mut world = World::new(phone, mac, false);
    world.connect();
    world.run();
    assert_eq!(world.seen[1], ["Yourself"]);
    assert!(["Yourself", "Failed"].contains(&world.seen[0].last().unwrap().as_str()), "{:?}", world.seen);
    world.assert_nothing_kept();
}

#[test]
fn nobody_can_present_somebody_elses_log() {
    let kims = log_of(&[21, 24], 90);
    for shows in [false, true] {
        let liar = liar(&kims, 21, with(1));
        let mut world = if shows { World::new(liar, sam(), false) } else { World::new(sam(), liar, false) };
        world.connect();
        world.run();
        let sam = usize::from(shows);
        assert_eq!(world.seen[sam].last().unwrap(), "Failed");
        assert!(!world.seen[sam].iter().any(|seen| seen.starts_with("ask")), "nobody is asked");
        world.assert_nothing_kept();
    }
}

#[test]
fn a_proof_from_another_session_is_worth_nothing() {
    let kims = log_of(&[21, 24], 90);
    let signed = Arc::new(Mutex::new(Vec::new()));
    let mut kim = Owned::all(&[21, 24], &kims, "Kim").remove(0);
    let log = signed.clone();
    kim.sign = Arc::new(move |bytes| {
        log.lock().unwrap().push(sign(21, bytes));
        log.lock().unwrap().last().cloned()
    });
    let mut world = World::new(sam(), kim, false);
    world.connect();
    world.run();
    world.assert_added();

    // The proof is the first thing that Kim's phone signs in a session.
    let proof = signed.lock().unwrap()[0].clone();
    let mut world = World::new(sam(), liar(&kims, 21, Arc::new(move |_| Some(proof.clone()))), false);
    world.connect();
    world.run();
    assert_eq!(world.seen[0], ["hide", "Failed"]);
    world.assert_nothing_kept();
}

#[test]
fn a_removed_or_limited_device_cannot_add_anybody() {
    let mut log = log_of(&ANA, 0);
    let removed = Owned::all(&ANA, &log, "Ana").remove(1);
    remove(&mut log, 1, 4);
    // Sam only sees that it's removed if he knows the newer log, and he does if he knows Ana.
    let mut phone = Owned::all(&ANA[..1], &log, "Ana").remove(0);
    let mut sam = sam();
    meet(&mut phone, &mut sam, 200);
    let mut world = World::new(sam, removed, false);
    world.connect();
    world.run();
    assert_eq!(world.seen[0], ["hide", "Failed"]);

    let mut log = log_of(&ANA, 0);
    let before = ana();
    append(&mut log, Change::SetPolicy { device: id(4), policy: Policy { may_send: false, ..Policy::UNRESTRICTED } }, &[1]);
    let limited = Owned { log, ..before };
    assert!(Adding::new(limited.people()).is_err());
}

#[test]
fn there_can_be_500_people() {
    let mut ana = ana();
    let mut sam = sam();
    meet(&mut ana, &mut sam, 200);
    let one = ana.people().people().get(&sam.log.id()).unwrap().details.clone().unwrap().details.content().clone();
    let ana_id = ana.log.id();
    let mut kept = ana.people();
    let others = (0..499).map(|n: u16| {
        let log = log_of(&[41 + (n / 250) as u8 * 3], (n % 250) as u8);
        let person = log.id();
        let part = standing_part(ana_id, person, Number::next(None, &ana.log).unwrap(), id(4), Standing { added: true, time: 1 });
        let signature = sign(6, part.signed_bytes());
        let standing = part.with_signature(signature);
        let part = details_part(ana_id, person, Number::next(None, &ana.log).unwrap(), id(4), one.clone());
        let signature = sign(4, part.signed_bytes());
        (person, Person { standing, details: Some(KnownPerson { details: part.with_signature(signature), log: Histories::one(log) }) })
    });
    let others = People::new(None, others);
    assert_eq!(others.iter().count(), 499);
    kept.merge(others, 200, &mut rng()).unwrap();
    kept.save(&mut ana.store, None, &mut rng()).unwrap();

    // Somebody who's there already can be added again.
    meet(&mut ana, &mut sam, 300);
    let kim = Owned::all(&[21], &log_of(&[21], 90), "Kim").remove(0);
    let mut world = World::new(ana, kim, false);
    world.connect();
    world.run();
    assert_eq!(world.seen[0], ["hide", "TooManyPeople"]);
    world.assert_nothing_kept_of(1);
}

#[test]
fn a_log_with_two_histories_must_be_settled_first() {
    let (mut ana, mut sam) = (ana(), sam());
    meet(&mut ana, &mut sam, 200);
    // Sam's devices each made another change to the same log.
    let (mut one, mut other) = (sam.log.clone(), sam.log.clone());
    add_device(&mut one, 11, 31);
    add_device(&mut other, 11, 34);
    sam.learn(&one);
    let mut world = World::new(ana, sam.clone(), false);
    world.connect();
    world.run();
    world.assert_added();
    let [ana, _] = world.owned;
    let sam = Owned { log: other, ..sam };
    let mut world = World::new(ana, sam, false);
    world.connect();
    world.run();
    assert_eq!(world.seen[0], ["hide", "TwoHistories"]);
}

#[test]
fn adding_again_leaves_one_with_new_keys() {
    let (mut ana, mut sam) = (ana(), sam());
    meet(&mut ana, &mut sam, 200);
    let person = sam.log.id();
    ana.change(210, |people| people.rename(person, Some(name("Sammy")), 210, &mut rng()));
    let (before, ana_before) = (ana.details(person).unwrap(), ana.clone());
    let mut world = World::new(sam, ana, false);
    world.now = 300;
    world.connect();
    world.run();
    world.assert_added();
    assert!(world.seen[1].contains(&"ask Sam again".into()), "{:?}", world.seen);
    let after = world.owned[1].details(person).unwrap();
    assert_eq!(world.owned[1].names(), ["Sammy"]);
    assert_ne!(before.drops.last(), after.drops.last());
    assert_ne!(before.nearby.last(), after.nearby.last());
    assert_eq!(after.drops[0], before.drops[0], "the old one still works for a while");
    assert_eq!(world.owned[1].people().notes_sent(&person), 2);
    let standing = |owned: &Owned| owned.people().everybody().get(&person).unwrap().standing.clone();
    assert_eq!(standing(&world.owned[1]).content().time, standing(&ana_before).content().time, "they were never removed");
}

#[test]
fn a_removed_person_can_be_added_again() {
    let (mut ana, mut sam) = (ana(), sam());
    meet(&mut ana, &mut sam, 200);
    let person = sam.log.id();
    ana.change(210, |people| people.remove(person, 210));
    assert!(ana.names().is_empty() && ana.store.last_notes(person).unwrap().is_empty());
    meet(&mut ana, &mut sam, 300);
    assert_eq!(ana.names(), ["Sam"]);
    // Sam's devices ignore notes with older numbers.
    assert_eq!(ana.people().notes_sent(&person), 2);
}

#[test]
fn a_second_device_that_saw_the_code_ends_the_session() {
    let mut shown = PairingSession::show_code(Party::Person(Box::new(ana().adding())), &mut rng(), at(0)).unwrap();
    let code = read_person_code(&shown.code_text(&[], &mut rng(), at(0)).unwrap()).unwrap();
    let scan = || PairingSession::scanned_person(sam().adding(), &code, &mut rng(), at(1)).unwrap();
    let mut scanned = [scan(), scan()];
    let mut to_scanned = [vec![], vec![]];
    let mut last = vec![];
    for side in [0, 1] {
        assert_eq!(shown.opened(side as u64, Carrier::Network, at(1)), []);
        let Step::Send(_, first) = scanned[side].opened(side as u64, Carrier::Network, at(1)).remove(0) else { panic!() };
        last = shown.received(side as u64, &first, &mut rng(), at(2));
        for step in &last {
            if let Step::Send(id, bytes) = step {
                to_scanned[usize::try_from(*id).unwrap()].extend_from_slice(bytes);
            }
        }
    }
    assert_eq!(last.last(), Some(&Step::Ended(Ending::CodeUsedTwice)));
    for side in [0, 1] {
        let steps = scanned[side].received(side as u64, &to_scanned[side], &mut rng(), at(2));
        assert_eq!(steps.last(), Some(&Step::Ended(Ending::CodeUsedTwice)));
    }
}

/// Digits don't say what they're for, so the wrong kind must look like a wrong code.
#[test]
fn digits_for_a_device_never_add_a_person() {
    let device = || {
        let owned = ana();
        let keeper = owned.keeper();
        Party::Existing { me: keeper.me, name: name("Ana's Mac"), log: keeper.log, secrets: keeper.secrets }
    };
    let person = || Party::Person(Box::new(sam().adding()));
    for (shows, types) in [(device(), person()), (person(), Party::New { me: common::device(31), name: name("New") })] {
        let mut shown = PairingSession::show_digits(shows, &[], &[], &mut rng(), at(0)).unwrap();
        let mut typed = PairingSession::typed(types, shown.digits(at(1)).unwrap().clone(), at(1));
        let mut to_typed = shown.opened(1, Carrier::Network, at(1));
        let mut to_shown = typed.opened(1, Carrier::Network, at(1));
        let mut endings = Vec::new();
        for _ in 0..10 {
            let (from_shown, from_typed) = (std::mem::take(&mut to_typed), std::mem::take(&mut to_shown));
            for (steps, session, answers) in [(from_shown, &mut typed, &mut to_shown), (from_typed, &mut shown, &mut to_typed)] {
                for step in steps {
                    match step {
                        Step::Send(id, bytes) => {
                            answers.extend(session.received(id, &bytes, &mut rng(), at(1)));
                            if answers.pop_if(|last| *last == Step::CheckAnswer).is_some() {
                                answers.extend(session.check_answer());
                            }
                        }
                        Step::Ended(ending) => endings.push(ending),
                        Step::Close(_) => {}
                        other => panic!("{other:?}"),
                    }
                }
            }
        }
        assert_eq!(endings, [Ending::WrongCode; 2]);
    }
}

#[test]
fn a_name_is_needed_first() {
    let ana = Owned { store: MemoryStore::default(), ..ana() };
    assert!(Adding::new(ana.people()).is_err());
}
