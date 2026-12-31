//! The list of people that all of an owner's devices share.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::{MAX_PEOPLE_BYTES, Malformed, decode_people, encode_log, encode_people};
use common::*;

/// Ana owns the list. She has a phone, with keys 1 to 3, and a Mac, with keys 4 to 6.
const ANA: u8 = 1;
const ANAS_MAC: u8 = 4;
const SAM: u8 = 11;
const KIM: u8 = 21;
const NOW: u64 = 1_800_000_000;
const SECRET: OwnerSecret = OwnerSecret([77; 32]);

fn ana() -> IdentityLog {
    log_of(&[ANA, ANAS_MAC], 0)
}
fn sam() -> IdentityLog {
    log_of(&[SAM, SAM + 3], 50)
}
fn kim() -> IdentityLog {
    log_of(&[KIM], 90)
}
fn number(number: u64) -> Number {
    Number::new(number).unwrap()
}
fn details(name_: &str, seed: u8) -> Details {
    Details {
        name: name(name_),
        own_name_for_them: (seed.is_multiple_of(2)).then(|| name("Them")),
        drops: vec![MadeDrop { time: NOW, seed: DropSeed([seed; 32]) }],
        nearby: vec![MadeKey { key: NumberedKey { number: number(1), key: NearbyKey([seed + 1; 32]) }, time: NOW, confirmed: true }],
        their_drop: DropAt { relay: Some("https://sam.example".into()), seed: DropSeed([seed + 2; 32]) },
        their_nearby: vec![NumberedKey { number: number(1), key: NearbyKey([seed + 3; 32]) }],
        their_fallbacks: Vec::new(),
    }
}
fn standing(person: EntryHash, n: u64, by: u8, added: bool) -> SignedPart<Standing> {
    let part = standing_part(ana().id(), person, number(n), id(by), Standing { added, time: NOW });
    let signature = sign(if added { by + 2 } else { by }, part.signed_bytes());
    part.with_signature(signature)
}
fn known(log: &IdentityLog, n: u64, by: u8, details: Details) -> KnownPerson {
    let part = details_part(ana().id(), log.id(), number(n), id(by), details);
    let signature = sign(by, part.signed_bytes());
    KnownPerson { details: part.with_signature(signature), log: Histories::one(log.clone()) }
}
fn added(log: &IdentityLog, n: u64, by: u8, details: Details) -> (EntryHash, Person) {
    (log.id(), Person { standing: standing(log.id(), n, by, true), details: Some(known(log, n, by, details)) })
}
fn removed(log: &IdentityLog, n: u64, by: u8) -> (EntryHash, Person) {
    (log.id(), Person { standing: standing(log.id(), n, by, false), details: None })
}
fn own_name(n: u64, by: u8, text: &str) -> SignedPart<DeviceName> {
    let part = own_name_part(ana().id(), number(n), id(by), name(text));
    let signature = sign(by, part.signed_bytes());
    part.with_signature(signature)
}
fn people() -> People {
    People::new(Some(own_name(1, ANA, "Ana")), [added(&sam(), 1, ANA, details("Sam", 40)), removed(&kim(), 2, ANAS_MAC)])
}
fn merged<'a>(lists: impl IntoIterator<Item = &'a People>) -> People {
    let mut all = People::default();
    lists.into_iter().for_each(|list| all.merge(list.clone()));
    all
}

#[test]
fn only_the_owners_devices_can_read_it() {
    let sealed = seal_people(&people(), &SECRET, 0, &mut rng()).unwrap();
    assert_eq!(sealed.len(), 12 + 64 * 1024 + 16);
    assert_eq!(open_people(&sealed, &SECRET, 0, &ana()).unwrap(), people());
    assert!(open_people(&sealed, &SECRET, 1, &ana()).is_err(), "another number");
    assert!(open_people(&sealed, &OwnerSecret([78; 32]), 0, &ana()).is_err(), "another secret");
    assert!(open_people(&sealed, &SECRET, 0, &sam()).is_err(), "another owner, who is also in the list");
    assert!(open_people(&vec![0; MAX_PEOPLE_BYTES + 1], &SECRET, 0, &ana()).is_err());
}

#[test]
fn only_parts_by_devices_that_may_change_it_count() {
    let check = |people: &People, log: &IdentityLog| decode_people(&encode_people(people).unwrap(), log.id()).unwrap().check(log);
    let everything = people();
    assert_eq!(check(&everything, &ana()), everything);

    // The Mac removed Kim. Once it's gone itself, that doesn't count.
    let mut log = ana();
    remove(&mut log, ANA, ANAS_MAC);
    let left = check(&everything, &log);
    assert!(left.get(&kim().id()).is_none() && left.get(&sam().id()).is_some());

    let mut limited = ana();
    let policy = Policy { may_send: false, ..Policy::UNRESTRICTED };
    append(&mut limited, Change::SetPolicy { device: id(ANAS_MAC), policy }, &[ANA]);
    assert!(check(&everything, &limited).get(&kim().id()).is_none());

    // Adding needs the admin key, so malware that can only sign can't add anybody.
    let (person, mut sam_added) = added(&sam(), 1, ANA, details("Sam", 40));
    let part = standing_part(ana().id(), person, number(1), id(ANA), Standing { added: true, time: NOW });
    let signature = sign(ANA, part.signed_bytes());
    sam_added.standing = part.with_signature(signature);
    assert_eq!(check(&People::new(None, [(person, sam_added)]), &ana()), People::default());

    // Details by nobody leave the person, but say nothing about them.
    let (person, mut sam_added) = added(&sam(), 1, ANA, details("Sam", 40));
    sam_added.details = Some(known(&sam(), 1, SAM, details("Sam", 40)));
    let left = check(&People::new(Some(own_name(1, SAM, "Not Ana")), [(person, sam_added)]), &ana());
    assert!(left.get(&person).unwrap().details.is_none() && left.own_name().is_none());

    // A number from the future would stay the highest for ever.
    let far = People::new(None, [added(&sam(), 1 << 32 | 1, ANA, details("Sam", 40))]);
    assert_eq!(check(&far, &ana()), People::default());
    assert_eq!(check(&far, &log), far);
}

#[test]
fn newer_changes_win() {
    let first = People::new(None, [added(&sam(), 1, ANA, details("Sam", 40))]);
    let gone = People::new(None, [removed(&sam(), 2, ANAS_MAC)]);
    let again = People::new(None, [added(&sam(), 3, ANA, details("Sam again", 60))]);
    assert_eq!(merged([&gone, &first]), gone);
    assert_eq!(merged([&again, &first, &gone]), again);
    let at_once = People::new(None, [added(&sam(), 2, ANA, details("Sam", 40))]);
    assert_eq!(merged([&at_once, &gone]), gone, "removed wins");
}

/// One device signs the list again while it doesn't know yet that Sam removed a device.
#[test]
fn a_removal_in_a_persons_log_is_never_forgotten() {
    let mut newer = sam();
    remove(&mut newer, SAM, SAM + 3);
    let knows = People::new(None, [added(&newer, 1, ANA, details("Sam", 40))]);
    let signed_again = People::new(None, [added(&sam(), 2, ANAS_MAC, details("Sam", 60))]);
    for both in [merged([&knows, &signed_again]), merged([&signed_again, &knows])] {
        let sam = both.get(&newer.id()).unwrap().details.as_ref().unwrap();
        assert_eq!(sam.log.settled(), Some(&newer));
        assert_eq!(sam.details.number(), number(2));
    }
}

/// One device was away while the owner removed Sam, whose log had two histories, and added them again.
#[test]
fn only_removing_and_adding_again_settles_two_histories() {
    let (mut one, mut other, mut longer) = (sam(), sam(), sam());
    remove(&mut one, SAM, SAM + 3);
    remove(&mut other, SAM + 3, SAM);
    remove(&mut longer, SAM, SAM + 3);
    append(&mut longer, Change::SetRelay { sealed_relay: None }, &[SAM]);
    let list = |logs: &[&IdentityLog], n, time| {
        let (person, mut added) = added(logs[0], n, ANA, details("Sam", 40));
        let part = standing_part(ana().id(), person, number(n), id(ANA), Standing { added: true, time });
        let signature = sign(ANA + 2, part.signed_bytes());
        added.standing = part.with_signature(signature);
        logs.iter().for_each(|log| assert!(added.details.as_mut().unwrap().log.learn(log)));
        People::new(None, [(person, added)])
    };
    let settled = |lists: [&People; 2]| {
        let [log, same] = [lists, [lists[1], lists[0]]].map(|lists| merged(lists).get(&one.id()).unwrap().details.clone().unwrap().log);
        assert_eq!(log, same);
        log.settled().cloned()
    };
    let before = list(&[&one, &other], 1, NOW);
    assert_eq!(settled([&before, &list(&[&one], 3, NOW + 9)]), Some(one.clone()));
    assert_eq!(settled([&list(&[&longer, &other], 1, NOW), &list(&[&one], 3, NOW + 9)]), Some(longer), "a longer copy still counts");
    assert_eq!(settled([&before, &list(&[&one], 3, NOW)]), None, "only approved again");
    assert_eq!(settled([&list(&[&other], 3, NOW + 9), &list(&[&one], 3, NOW + 9)]), None, "a new conflict");
}

/// Three devices change their copies, and sometimes meet. Then some of the versions that existed at
/// any time arrive in every order. Merging doesn't look at signatures, so they aren't real here.
#[test]
fn the_order_never_matters() {
    let owner = EntryHash([9; 32]);
    let logs: Vec<Vec<IdentityLog>> = [SAM, KIM]
        .map(|first| {
            let mut log = log_of(&[first, first + 3, first + 6], first);
            remove(&mut log, first, first + 3);
            remove(&mut log, first, first + 6);
            (1..=log.entries().len()).map(|length| log.first(length).unwrap()).collect()
        })
        .to_vec();
    let mut dice = Dice(20);
    let (mut same, mut with_a_removal) = (0, 0);
    for _ in 0..4000 {
        let mut devices = vec![People::default(); 3];
        let mut versions = Vec::new();
        for _ in 0..3 + dice.roll(12) {
            let at = dice.roll(3) as usize;
            let history = &logs[dice.roll(2) as usize];
            let person = history[0].id();
            let fake = Signature::new(&[dice.roll(250) as u8; Signature::BYTES]).unwrap();
            let by = DeviceId([at as u8; 32]);
            let now = devices[at].get(&person).cloned();
            let next = number(now.as_ref().map_or(0, |now| now.standing.number().get()) + 1);
            let standing = |added| standing_part(owner, person, next, by, Standing { added, time: NOW }).with_signature(fake.clone());
            let details = |n, seed| details_part(owner, person, n, by, details("Somebody", seed)).with_signature(fake.clone());
            let log = Histories::one(history[dice.roll(history.len() as u64) as usize].clone());
            let change = match (dice.roll(6), now) {
                (0, _) => {
                    let other = devices[dice.roll(3) as usize].clone();
                    devices[at].merge(other);
                    versions.push(devices[at].clone());
                    continue;
                }
                (1, _) => {
                    let n = devices[at].own_name().map_or(0, |part| part.number().get()) + 1;
                    let part = own_name_part(owner, number(n), by, name("Ana")).with_signature(fake);
                    devices[at].merge(People::new(Some(part), []));
                    versions.push(devices[at].clone());
                    continue;
                }
                (2, Some(_)) => Person { standing: standing(false), details: None },
                (3, Some(Person { standing, details: Some(known) })) => {
                    let n = number(known.details.number().get() + 1);
                    Person { standing, details: Some(KnownPerson { details: details(n, dice.roll(200) as u8), log: known.log }) }
                }
                (4, Some(Person { standing, details: Some(known) })) => Person { standing, details: Some(KnownPerson { log, ..known }) },
                _ => Person { standing: standing(true), details: Some(KnownPerson { details: details(next, dice.roll(200) as u8), log }) },
            };
            devices[at].merge(People::new(None, [(person, change)]));
            versions.push(devices[at].clone());
        }
        let picked: Vec<People> = (0..4).map(|_| versions[dice.roll(versions.len() as u64) as usize].clone()).collect();
        let results: Vec<People> = orders(4).iter().map(|order| merged(order.iter().map(|at| &picked[*at]))).collect();
        let signed = |list: &People| {
            let person =
                |(id, person): (&EntryHash, &Person)| (*id, person.standing.clone(), person.details.as_ref().map(|known| known.details.clone()));
            (list.own_name().cloned(), list.iter().map(person).collect::<Vec<_>>())
        };
        assert!(results.iter().all(|result| signed(result) == signed(&results[0])));
        assert_eq!(merged([&merged(&picked[..2]), &merged(&picked[2..])]).iter().count(), results[0].iter().count());
        // A removal also forgets the log. So whether an entry is still known after somebody was
        // added again can depend on the order, but only until the devices meet.
        if picked.iter().flat_map(People::iter).all(|(_, person)| person.standing.content().added) {
            assert!(results.iter().all(|result| *result == results[0]));
            same += 1;
        } else {
            let all = merged(&results);
            assert!(results.iter().all(|result| merged([result, &all]) == all && merged([&all, result]) == all));
            with_a_removal += 1;
        }
    }
    assert!(same > 500 && with_a_removal > 500, "{same} {with_a_removal}");
}

#[test]
fn the_oldest_removed_people_are_forgotten() {
    let (ana, by) = (ana().id(), id(ANA));
    let gone = |n: u16| {
        let person = EntryHash(core::array::from_fn(|at| n.to_be_bytes()[at % 2]));
        let standing = Standing { added: false, time: u64::from(n) };
        let standing = standing_part(ana, person, number(1), by, standing).with_signature(Signature::new(&[1; Signature::BYTES]).unwrap());
        (person, Person { standing, details: None })
    };
    let lists = [People::new(None, (0..300).map(gone)), People::new(None, (200..450).map(gone)), People::new(None, (450..600).map(gone))];
    let newest = People::new(None, (100..600).map(gone));
    assert_eq!(newest.iter().count(), MAX_REMOVED_PEOPLE);
    for order in orders(3) {
        assert_eq!(merged(order.iter().map(|at| &lists[*at])), newest);
    }
    assert!(decode_people(&encode_people(&newest).unwrap(), ana).is_ok());
}

/// Otherwise one person with a huge log could keep the owner's devices from sharing the list.
#[test]
fn the_longest_logs_are_left_out_if_it_would_be_too_large() {
    let first = 80;
    let mut long = log_of(&(0..16).map(|n| first + 3 * n).collect::<Vec<_>>(), 7);
    for next in 1..=25 {
        remove(&mut long, first, first + 3 * next);
        add_device(&mut long, first, first + 3 * (next + 15));
    }
    let (_, with_long_log) = added(&long, 1, ANA, details("Long", 40));
    let with_long_logs = (1..=99).map(|n| (EntryHash([n; 32]), with_long_log.clone()));
    let list = People::new(None, with_long_logs.chain([added(&sam(), 1, ANA, details("Sam", 40))]));
    let encoded = encode_people(&list).unwrap();
    let size = encode_log(long.entries()).len();
    assert!(encoded.len() <= MAX_PEOPLE_BYTES - 64 * 1024 && encoded.len() + size > MAX_PEOPLE_BYTES - 64 * 1024 - 8);
    let short = encode_log(sam().entries());
    assert!(encoded.windows(short.len()).any(|window| window == short), "the short one stays");
    assert!(seal_people(&list, &SECRET, 0, &mut rng()).unwrap().len() <= MAX_PEOPLE_BYTES);
}

/// People who use everything the app does. There's room for 250 with three devices each, and for as many
/// as there can be with five each if their logs are left out.
#[test]
fn everybody_fits_with_all_their_devices() {
    let (list, logs) = size_of_people(&[41, 44, 47]);
    assert!((list + logs) * 250 < MAX_PEOPLE_BYTES - 64 * 1024, "{list} and {logs} bytes");
    let (list, _) = size_of_people(&[41, 44, 47, 50, 53]);
    assert!(list * MAX_PEOPLE < MAX_PEOPLE_BYTES - 64 * 1024, "{list} bytes");
}

/// How much each person with these devices takes, without their log, and how long that is.
fn size_of_people(devices: &[u8]) -> (usize, usize) {
    // Making all of them takes minutes.
    const PEOPLE: usize = 20;
    let mut logs = 0;
    let list = People::new(
        None,
        (0..PEOPLE as u8).map(|n| {
            let mut all = details("Somebody with quite a long name", 40);
            all.drops.push(MadeDrop { time: NOW + 1, seed: DropSeed([90; 32]) });
            all.nearby.push(MadeKey { key: NumberedKey { number: number(2), key: NearbyKey([91; 32]) }, time: NOW + 1, confirmed: false });
            all.their_nearby.push(NumberedKey { number: number(2), key: NearbyKey([92; 32]) });
            let log = log_of(devices, n);
            logs += encode_log(log.entries()).len();
            added(&log, 1, ANA, all)
        }),
    );
    let size = encode_people(&list).unwrap().len();
    ((size - logs) / PEOPLE, logs / PEOPLE)
}

#[test]
fn shared_vectors_match() {
    let ana = ana();
    let mut two = sam();
    remove(&mut two, SAM, SAM + 3);
    let mut other = sam();
    remove(&mut other, SAM + 3, SAM);
    let mut disagreeing = added(&two, 1, ANA, details("Sam", 40));
    assert!(disagreeing.1.details.as_mut().unwrap().log.learn(&other));
    let mut full = details("Kim", 60);
    full.drops.push(MadeDrop { time: NOW + 1, seed: DropSeed([90; 32]) });
    full.nearby.push(MadeKey { key: NumberedKey { number: number(2), key: NearbyKey([91; 32]) }, time: NOW + 1, confirmed: false });
    full.their_nearby.push(NumberedKey { number: number(2), key: NearbyKey([92; 32]) });
    full.their_drop.relay = None;
    let new = NewFallback::new(id(KIM), ana.id(), NOW, &mut Counting(3)).unwrap();
    full.their_fallbacks.push(new.signed(sign(KIM, &new.to_sign())));
    let everything = People::new(Some(own_name(1, ANA, "Ana")), [disagreeing, added(&kim(), 2, ANAS_MAC, full)]);

    let plain = |people: &People| encode_people(people).unwrap();
    let mut cases = Vec::new();
    for (title, list) in
        [("nobody", People::default()), ("one person, and one who was removed", people()), ("two histories, and everything twice", everything)]
    {
        let mut fields = vec![("owner_log", quoted(&encode_log(ana.entries()))), ("list", quoted(&plain(&list)))];
        // One is enough, because of the padding.
        if list == people() {
            let sealed = seal_people(&list, &SECRET, 0, &mut Counting(5)).unwrap();
            assert_eq!(open_people(&sealed, &SECRET, 0, &ana).unwrap(), list);
            fields.extend([("owner_secret", quoted(&SECRET.0)), ("secret_number", "0".into()), ("sealed", quoted(&sealed))]);
        }
        cases.push(case(title, None, &fields));
    }

    let mut without_mac = ana.clone();
    remove(&mut without_mac, ANA, ANAS_MAC);
    let checked = decode_people(&plain(&people()), ana.id()).unwrap().check(&without_mac);
    let fields =
        [("owner_log", quoted(&encode_log(without_mac.entries()))), ("list", quoted(&plain(&people()))), ("counts", quoted(&plain(&checked)))];
    cases.push(case("a part by a removed device", None, &fields));

    let [first, gone, again] = [
        People::new(Some(own_name(2, ANA, "Ana")), [added(&two, 1, ANA, details("Sam", 40))]),
        People::new(Some(own_name(1, ANAS_MAC, "Annie")), [removed(&sam(), 2, ANAS_MAC)]),
        People::new(None, [added(&sam(), 3, ANA, details("Sam again", 60)), added(&kim(), 1, ANA, details("Kim", 80))]),
    ];
    let renamed = People::new(
        None,
        [(sam().id(), Person { standing: standing(sam().id(), 1, ANA, true), details: Some(known(&sam(), 2, ANAS_MAC, details("Samuel", 40))) })],
    );
    let same_number = People::new(None, [added(&sam(), 1, ANAS_MAC, details("Sam", 60))]);
    let removed_at_once = People::new(None, [removed(&sam(), 1, ANAS_MAC)]);
    for (title, lists) in [
        ("a new name, and an older copy with more of the log", vec![&first, &renamed]),
        ("signed again with less of the log", vec![&first, &again]),
        ("removed later", vec![&first, &gone]),
        ("removed at the same time", vec![&first, &removed_at_once]),
        ("removed and added again", vec![&gone, &again]),
        ("equal numbers", vec![&first, &same_number]),
    ] {
        let result = merged(lists.iter().copied());
        assert_eq!(result, merged(lists.iter().rev().copied()), "{title}");
        let fields = [("lists", list(lists.iter().map(|list| quoted(&plain(list))))), ("merged", quoted(&plain(&result)))];
        cases.push(case(title, None, &fields));
    }

    let good = plain(&people());
    let find = |bytes: &[u8], part: &[u8]| bytes.windows(part.len()).position(|window| window == part).unwrap();
    let kims = find(&good, &kim().id().0);
    let sams = find(&good, &sam().id().0);
    let owner_in_it = plain(&People::new(None, [removed(&ana, 1, ANA)]));
    let mut swapped = details("Sam", 40);
    swapped.nearby.push(swapped.nearby[0].clone());
    let mut no_drop = details("Sam", 40);
    no_drop.drops.clear();
    let mut plain_http = details("Sam", 40);
    plain_http.their_drop.relay = Some("http://sam.example".into());
    let with = |details: Details| plain(&People::new(None, [added(&sam(), 1, ANA, details)]));
    let mut wrong_log = added(&sam(), 1, ANA, details("Sam", 40));
    wrong_log.1.details.as_mut().unwrap().log = Histories::one(kim());
    // Kim's standing starts after her ID: an array, a number of one byte, and whether she's added.
    let kims_number = kims + 32 + 1;
    let mut twice = good.clone();
    let (a, b) = (sams.min(kims), sams.max(kims));
    let id_of_first: Vec<u8> = twice[a..a + 32].to_vec();
    twice[b..b + 32].copy_from_slice(&id_of_first);
    for (title, bytes, reason) in [
        ("cut short", good[..good.len() - 1].to_vec(), Malformed::Invalid),
        ("one byte more", [good.as_slice(), &[0]].concat(), Malformed::NotCanonical),
        ("another version", changed(&good, 1, 2, 3), Malformed::UnknownVersion),
        ("the same person twice", twice, Malformed::Invalid),
        ("the owner", owner_in_it, Malformed::Invalid),
        ("a number with a count of 0", changed(&good, kims_number, 2, 0), Malformed::Invalid),
        ("nearby keys with the same number", with(swapped), Malformed::Invalid),
        ("no drop", with(no_drop), Malformed::Invalid),
        ("a relay without TLS", with(plain_http), Malformed::Invalid),
        ("somebody else's log", plain(&People::new(None, [(sam().id(), wrong_log.1)])), Malformed::Invalid),
    ] {
        assert_eq!(decode_people(&bytes, ana.id()).map(|_| ()), Err(reason), "{title}");
        cases.push(case(title, Some(format!("{reason:?}")), &[("owner", quoted(&ana.id().0)), ("list", quoted(&bytes))]));
    }
    // Cutting or changing it anywhere never panics.
    for at in 0..good.len() {
        let _ = decode_people(&good[..at], ana.id());
    }
    check_vectors("person-list", &cases);
}
