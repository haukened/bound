//! One owner's list of people on several devices, which change it apart and meet in any order.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use bound_client::*;
use bound_domain::*;
use common::{owners::*, *};

const DAY: u64 = 24 * 60 * 60;
const ANA: [u8; 3] = [1, 4, 7];

/// Ana has a phone, a Mac and an iPad.
fn anas() -> Vec<Owned> {
    Owned::all(&ANA, &log_of(&ANA, 0), "Ana")
}
fn sam() -> Owned {
    Owned::all(&[11, 14], &log_of(&[11, 14], 50), "Sam").remove(0)
}
fn kim() -> Owned {
    Owned::all(&[21], &log_of(&[21], 90), "Kim").remove(0)
}
/// Everybody exchanges lists with everybody.
fn settle(devices: &mut [Owned], now: u64) {
    for _ in 0..2 {
        for one in 0..devices.len() {
            for other in one + 1..devices.len() {
                exchange(devices, one, other, now);
            }
        }
    }
}
fn assert_same(devices: &[Owned]) {
    for device in &devices[1..] {
        assert_eq!(summary(device), summary(&devices[0]));
        assert!(device.people().people() == devices[0].people().people());
    }
}
/// What a difference can be about, short enough to read.
fn summary(device: &Owned) -> Vec<String> {
    let people = device.people().people();
    let person = |person: &Person| {
        let details = person.details.as_ref().map(|known| (known.details.number(), known.details.by(), known.details.content().clone()));
        let details = details.map(|(number, by, content)| {
            let nearby: Vec<_> = content.nearby.iter().map(|made| (made.key.number, made.key.key.0[0], made.confirmed)).collect();
            let drops: Vec<_> = content.drops.iter().map(|drop| (drop.time, drop.seed.0[0])).collect();
            format!("{number:?} {by:?} {nearby:?} {drops:?} {:?}", content.own_name_for_them)
        });
        format!("{:?} {:?} {details:?}", person.standing.number(), person.standing.content())
    };
    people.iter().map(|(_, one)| person(one)).collect()
}
/// Like the other device's note, with some changes.
fn note(from: &Owned, to: &Owned, change: impl FnOnce(&mut NoteContents)) -> Note {
    let details = from.details(to.log.id()).unwrap();
    let mut contents = NoteContents {
        device: id(from.key),
        number: 2,
        time: 1000,
        name: name("Sam"),
        log: log_for_note(&from.log),
        drop: DropAt { relay: None, seed: details.drops.last().unwrap().seed.clone() },
        nearby: details.nearby.last().unwrap().key.clone(),
        prekeys: vec![],
        fallbacks: vec![],
        seen_log: LogHead { sequence: to.log.entries().len() as u64 - 1, hash: to.log.head() },
        seen_nearby: None,
    };
    change(&mut contents);
    let encoded = encode_note_contents(&contents);
    let signature = sign(from.key, &note_to_sign(from.log.id(), to.log.id(), &encoded));
    read_note(&encode_signed_note(&encoded, &signature), &Histories::one(from.log.clone()), to.log.id()).unwrap()
}

#[test]
fn a_person_added_on_one_device_is_on_all() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    // The iPad only meets the Mac, which signed nothing.
    exchange(&mut ana, 0, 1, 210);
    exchange(&mut ana, 1, 2, 220);
    assert_same(&ana);
    let person = sam.log.id();
    assert_eq!(ana[2].names(), ["Sam"]);
    assert_eq!(ana[2].details(person).unwrap().their_drop.seed, sam.details(ana[0].log.id()).unwrap().drops[0].seed);

    ana[2].change(300, |people| people.rename(person, Some(name("Sammy")), 300, &mut rng()));
    exchange(&mut ana, 2, 0, 310);
    assert_eq!(ana[0].names(), ["Sammy"]);
    ana[0].change(320, |people| people.rename(person, None, 320, &mut rng()));
    assert_eq!(ana[0].names(), ["Sam"]);
    ana[0].change(330, |people| people.use_name(person, name("Samuel"), 330, &mut rng()));
    ana[1].change(330, |people| people.set_own_name(name("Ana B")));
    settle(&mut ana, 340);
    assert_eq!(ana[2].names(), ["Samuel"]);
    assert_eq!(ana[2].people().people().own_name().unwrap().content().as_str(), "Ana B");
}

#[test]
fn removed_beats_renamed_wherever_it_happens() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    settle(&mut ana, 210);
    let person = sam.log.id();
    ana[0].change(300, |people| people.remove(person, 300));
    for text in ["One", "Two", "Three"] {
        ana[1].change(310, |people| people.rename(person, Some(name(text)), 310, &mut rng()));
    }
    assert_eq!(ana[1].names(), ["Three"]);
    settle(&mut ana, 320);
    assert_same(&ana);
    assert!(ana.iter().all(|device| device.names().is_empty()));
    assert!(ana.iter().all(|device| device.store.last_notes(person).unwrap().is_empty()), "also what they sent");
    assert!(ana[0].people().rename(person, None, 330, &mut rng()).is_err());
    assert!(ana[0].people().remove(person, 330).is_err(), "only once");
}

#[test]
fn a_device_that_missed_a_removal_is_known() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    settle(&mut ana, 210);
    let before = removed_people(&ana[1].people().people());
    assert!(!ana[0].people().is_missing_removals(&before));
    ana[0].change(300, |people| people.remove(sam.log.id(), 300));
    assert!(ana[0].people().is_missing_removals(&before));
    exchange(&mut ana, 0, 1, 310);
    assert!(!ana[0].people().is_missing_removals(&removed_people(&ana[1].people().people())));
}

/// With the same number, removing wins on both sides.
#[test]
fn removed_beats_added_again_at_the_same_time() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    settle(&mut ana, 210);
    let person = sam.log.id();
    ana[0].change(300, |people| people.remove(person, 300));
    meet(&mut ana[1], &mut sam, 300);
    settle(&mut ana, 310);
    assert_same(&ana);
    assert!(ana.iter().all(|device| device.names().is_empty()));
}

/// Devices change the list apart and meet in random orders. They always end up with the same list.
/// In every second round, one of them is removed, and the others hear of that when they meet.
#[test]
fn devices_that_meet_in_any_order_agree() {
    let (mut ana, mut sam, mut kim) = (anas(), sam(), kim());
    meet(&mut ana[0], &mut sam, 200);
    meet(&mut ana[1], &mut kim, 200);
    settle(&mut ana, 210);
    let (sams, kims) = (sam.log.id(), kim.log.id());
    for seed in 1..=6 {
        let mut dice = Dice(seed * 7919);
        let mut ana = ana.clone();
        let mut now = 1000;
        for step in 0..14 {
            now += 1;
            if step == 7 && seed % 2 == 0 {
                let mut log = ana[0].log.clone();
                remove(&mut log, ANA[0], ANA[2]);
                ana.truncate(2);
                ana[0].learn(&log);
            }
            let device = dice.roll(ana.len() as u64) as usize;
            let person = if dice.roll(2) == 0 { sams } else { kims };
            let has = ana[device].details(person).is_some();
            match dice.roll(6) {
                0 if has => ana[device].change(now, |people| people.remove(person, now)),
                1 if has => ana[device].change(now, |people| people.rename(person, Some(name(&format!("N{now}"))), now, &mut rng())),
                2 => ana[device].change(now, |people| people.set_own_name(name(&format!("Ana {now}")))),
                3 if person == sams => meet(&mut ana[device], &mut sam.clone(), now),
                3 => meet(&mut ana[device], &mut kim.clone(), now),
                _ => {
                    let one = dice.roll(ana.len() as u64) as usize;
                    let other = (one + 1) % ana.len();
                    let newest = ana[0].log.clone();
                    ana[one].learn(&newest);
                    ana[other].learn(&newest);
                    let list = ana[one].sealed();
                    ana[other].take(&list, now);
                }
            }
        }
        let newest = ana[0].log.clone();
        ana.iter_mut().for_each(|device| device.learn(&newest));
        settle(&mut ana, now + 1);
        ana[0].approve_again(now + 2);
        settle(&mut ana, now + 3);
        assert_same(&ana);
        for device in &ana {
            assert!(device.people().to_approve().is_empty());
            for (_, person) in device.people().people().iter() {
                if let Some(known) = &person.details {
                    let numbers: Vec<_> = known.details.content().nearby.iter().map(|made| made.key.number).collect();
                    assert!(numbers.is_sorted_by(|one, other| one < other), "seed {seed}: {numbers:?}");
                }
            }
        }
    }
}

/// Both devices make a key with the same number, so their owner can't tell which one Sam has.
#[test]
fn two_devices_that_add_the_same_person_at_once_agree_on_new_keys() {
    let mut ana = anas();
    let (mut sam, mut again) = (sam(), sam());
    meet(&mut ana[0], &mut sam, 200);
    meet(&mut ana[1], &mut again, 201);
    let person = sam.log.id();
    let made = [0, 1].map(|n| ana[n].details(person).unwrap());
    assert_eq!(made[0].nearby[0].key.number, made[1].nearby[0].key.number);
    settle(&mut ana, 210);
    assert_same(&ana);
    let details = ana[2].details(person).unwrap();
    let seeds = |details: &Details| details.drops.iter().map(|drop| drop.seed.clone()).collect::<Vec<_>>();
    // Sam may have either.
    assert!(made.iter().all(|one| seeds(&details).contains(&one.drops[0].seed)));
    assert!(made.iter().all(|one| details.nearby.iter().any(|key| key.key.key == one.nearby[0].key.key)));
    let newest = details.nearby.last().unwrap();
    assert!(newest.key.number > made[0].nearby[0].key.number && !newest.confirmed);
}

#[test]
fn removing_a_device_gives_everybody_new_keys() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    settle(&mut ana, 210);
    let person = sam.log.id();
    let before = ana[0].details(person).unwrap();

    // Any device can do it, also one that knows nothing of people. The others hear of the log only.
    let mut log = ana[0].log.clone();
    remove(&mut log, ANA[2], ANA[1]);
    let removed = ana.remove(1);
    ana.iter_mut().for_each(|device| device.learn(&log));
    for now in [300, 400] {
        ana[0].change(now, |_| Ok(()));
    }
    let after = ana[0].details(person).unwrap();
    assert_eq!((after.drops.len(), after.nearby.len()), (2, 2), "renewed once");
    assert_eq!((&after.drops[0], &after.nearby[0].key), (&before.drops[0], &before.nearby[0].key), "Sam doesn't know yet");
    assert_eq!(after.nearby[1].key.number.removals(), 1);
    assert!(!after.nearby[1].confirmed);
    settle(&mut ana, 500);
    assert_same(&ana);

    // The removed device can't read any of it, and nothing that it signs counts any more.
    let list = ana[0].sealed();
    assert!(removed.people().open(&list).is_err());
    let mut lost = removed;
    lost.change(310, |people| people.remove(person, 310));
    assert!(ana[0].people().open(&lost.sealed()).is_err());

    // The old keys go once Sam has the new ones, or after a while.
    assert_eq!(ana[1].details(person).unwrap().drops.len(), 2);
    let mut confirmed = ana[1].clone();
    let seen = ana[1].details(person).unwrap().nearby[1].key.number;
    let said = note(&sam, &confirmed, |note| note.seen_nearby = Some(seen));
    confirmed.change(600, |people| people.take_note(person, &said, &[], 600, &mut rng()));
    confirmed.change(610, |_| Ok(()));
    let left = confirmed.details(person).unwrap();
    assert_eq!((left.nearby.len(), left.nearby[0].key.number, left.drops.len()), (1, seen, 2));
    ana[1].change(500 + 31 * DAY, |_| Ok(()));
    let left = ana[1].details(person).unwrap();
    assert_eq!((left.nearby.len(), left.drops.len()), (2, 1));
    ana[1].change(500 + 91 * DAY, |_| Ok(()));
    assert_eq!(ana[1].details(person).unwrap().nearby.len(), 1);
}

/// The device that added Sam is removed. Only the owner can say again that he belongs there.
#[test]
fn people_added_by_a_removed_device_wait_for_the_owner() {
    let (mut ana, mut sam, mut kim) = (anas(), sam(), kim());
    meet(&mut ana[1], &mut sam, 200);
    meet(&mut ana[0], &mut kim, 200);
    ana[1].change(210, |people| people.set_own_name(name("Ana B")));
    settle(&mut ana, 220);
    let person = sam.log.id();
    ana[1].change(230, |people| people.rename(person, Some(name("Sammy")), 230, &mut rng()));
    settle(&mut ana, 240);
    let mut log = ana[0].log.clone();
    remove(&mut log, ANA[2], ANA[1]);
    ana.remove(1);
    ana.iter_mut().for_each(|device| device.learn(&log));

    ana[0].change(300, |_| Ok(()));
    assert_eq!(ana[0].names(), ["Kim"], "nothing goes to Sam or comes from him");
    let people = ana[0].people();
    assert_eq!(people.to_approve(), [person]);
    assert_eq!(people.people().own_name().unwrap().content().as_str(), "Ana B", "that takes no approval");
    let said = note(&sam, &ana[0], |_| {});
    assert!(ana[0].people().take_note(person, &said, &[], 300, &mut rng()).is_err());

    // Meeting changes nothing about it, and approving on one device is enough.
    settle(&mut ana, 310);
    assert!(ana.iter().all(|device| device.people().to_approve() == [person]));
    let (parts, wrong) = (ana[0].people().approve().unwrap(), sign(ANA[0], b"not the admin key"));
    assert!(ana[0].people().approved(parts, &[wrong], 320, &mut rng()).is_err());
    ana[0].approve_again(320);
    settle(&mut ana, 330);
    assert_same(&ana);
    assert!(ana.iter().all(|device| device.names().contains(&"Sammy".into()) && device.people().to_approve().is_empty()));
    assert_eq!(ana[1].details(person).unwrap().nearby.last().unwrap().key.number.removals(), 1);
}

#[test]
fn somebody_who_waits_can_be_removed_or_added_again() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[1], &mut sam, 200);
    settle(&mut ana, 210);
    let mut log = ana[0].log.clone();
    remove(&mut log, ANA[0], ANA[1]);
    ana.remove(1);
    ana.iter_mut().for_each(|device| device.learn(&log));
    let person = sam.log.id();
    let mut also = ana.clone();
    ana[0].change(300, |people| people.remove(person, 300));
    settle(&mut ana, 310);
    assert!(ana.iter().all(|device| device.names().is_empty() && device.people().to_approve().is_empty()));

    meet(&mut also[0], &mut sam, 300);
    settle(&mut also, 310);
    assert!(also.iter().all(|device| device.names() == ["Sam"] && device.people().to_approve().is_empty()));
}

/// Otherwise somebody would come back because the device that removed them was removed.
#[test]
fn a_removal_outlives_the_device_that_made_it() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    settle(&mut ana, 210);
    let person = sam.log.id();
    ana[1].change(220, |people| people.remove(person, 220));
    // The iPad still has Sam.
    exchange(&mut ana, 0, 1, 230);
    let mut log = ana[0].log.clone();
    remove(&mut log, ANA[0], ANA[1]);
    ana.remove(1);
    ana.iter_mut().for_each(|device| device.learn(&log));
    assert_eq!(ana[1].names(), ["Sam"]);
    settle(&mut ana, 300);
    assert_same(&ana);
    assert!(ana.iter().all(|device| device.names().is_empty()));
}

#[test]
fn a_limited_device_reads_the_list_and_changes_nothing() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    settle(&mut ana, 210);
    let person = sam.log.id();
    let mut log = ana[0].log.clone();
    append(&mut log, Change::SetPolicy { device: id(ANA[1]), policy: Policy { may_send: false, ..Policy::UNRESTRICTED } }, &[ANA[0]]);
    ana.iter_mut().for_each(|device| device.learn(&log));
    let mut limited = ana[1].people();
    assert_eq!(ana[1].names(), ["Sam"]);
    assert!(limited.rename(person, None, 300, &mut rng()).is_err() && limited.remove(person, 300).is_err());
    assert!(limited.set_own_name(name("No")).is_err());
    ana[0].change(300, |people| people.rename(person, Some(name("Sammy")), 300, &mut rng()));
    exchange(&mut ana, 0, 1, 310);
    assert_eq!(ana[1].names(), ["Sammy"]);
}

#[test]
fn the_newest_drop_goes_with_the_newest_nearby_key() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    let ana = &mut ana[0];
    let person = sam.log.id();
    let drop = |n: u8| DropAt { relay: None, seed: DropSeed([n; 32]) };
    let key = |n: u64| NumberedKey { number: Number::new(n).unwrap(), key: NearbyKey([n as u8; 32]) };
    let mut take = |note: &Note| {
        let last = ana.store.last_notes(person).unwrap();
        let mut people = ana.people();
        let is_new = people.take_note(person, note, &last, 900, &mut rng()).unwrap();
        people.save(&mut ana.store, None, &mut rng()).unwrap();
        (is_new, ana.details(person).unwrap())
    };
    let first = note(&sam, &Owned::new(1, &log_of(&ANA, 0)), |note| (note.drop, note.nearby) = (drop(50), key(5)));
    let (is_new, details) = take(&first);
    assert!(is_new);
    assert_eq!((details.their_drop.clone(), details.their_nearby.len()), (drop(50), 2));

    // One of Sam's other devices hasn't heard of the newest keys yet, although it wrote later.
    let to = Owned::new(1, &log_of(&ANA, 0));
    let late = note(&sam, &to, |note| (note.time, note.drop, note.nearby) = (5000, drop(40), key(4)));
    assert_eq!(take(&late).1.their_drop, drop(50));
    // The same key at another relay: the later note counts.
    let moved = DropAt { relay: Some("https://sam.example".into()), ..drop(50) };
    let said = note(&sam, &to, |note| (note.time, note.drop, note.nearby) = (6000, moved.clone(), key(5)));
    assert_eq!(take(&said).1.their_drop, moved);
    // Notes that were read already say nothing new.
    let old = note(&sam, &to, |note| (note.number, note.drop, note.nearby) = (1, drop(60), key(6)));
    let (is_new, details) = take(&old);
    assert!(!is_new);
    assert_eq!(details.their_drop, moved);
}

/// Neither has a relay. Both removed a device while they were apart, so each has new keys for the other.
#[test]
fn two_people_who_both_changed_keys_find_each_other_for_90_days() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    let ana = &mut ana[0];
    for (owned, by, removed) in [(&mut *ana, 1, 4), (&mut sam, 11, 14)] {
        let mut log = owned.log.clone();
        remove(&mut log, by, removed);
        owned.learn(&log);
        owned.change(1000, |_| Ok(()));
    }
    // What one advertises, and what the other tries.
    let recognizes = |now: u64, one: &mut Owned, other: &mut Owned| {
        for owned in [&mut *one, &mut *other] {
            owned.change(now, |_| Ok(()));
        }
        let theirs = one.details(other.log.id()).unwrap().their_nearby;
        let ours = other.details(one.log.id()).unwrap().nearby;
        theirs.iter().any(|theirs| ours.iter().any(|made| made.key == *theirs))
    };
    for (now, finds) in [(1000 + 90 * DAY - 1, true), (1000 + 90 * DAY, false)] {
        let (mut one, mut other) = (ana.clone(), sam.clone());
        assert_eq!(recognizes(now, &mut one, &mut other), finds);
        assert_eq!(recognizes(now, &mut other, &mut one), finds);
    }
}

/// Sam's Mac was stolen. The thief made changes as Sam, and Sam settled it with the recovery key.
#[test]
fn what_an_overruled_history_said_does_not_count() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    let (ana, person) = (&mut ana[0], sam.log.id());
    let to = Owned::new(1, &log_of(&ANA, 0));
    let mut thief = Owned::new(14, &sam.log);
    thief.take(&sam.sealed(), 300);
    let mut log = sam.log.clone();
    remove(&mut log, 14, 11);
    thief.learn(&log);
    thief.approve_again(300);
    let high = NumberedKey { number: Number::new(1 << 32 | 1 << 30).unwrap(), key: NearbyKey([66; 32]) };
    let stolen = DropAt { relay: Some("https://thief.example".into()), seed: DropSeed([66; 32]) };
    let said = note(&thief, &to, |note| (note.drop, note.nearby) = (stolen.clone(), high.clone()));
    ana.change(300, |people| people.take_note(person, &said, &[], 300, &mut rng()));
    let before = ana.details(person).unwrap();
    assert_eq!(before.their_drop, stolen);

    let recovery = NewIdentity::new(&device(11), &name("First"), 100, &mut Counting(50)).unwrap().recovery;
    let mut settled = sam.log.clone();
    remove(&mut settled, 11, 14);
    let settled = bound_client::settle(&settled, &log, &recovery).unwrap();
    sam.learn(&settled);
    let said = note(&sam, &to, |_| {});
    ana.change(400, |people| people.take_note(person, &said, &[], 400, &mut rng()));
    let after = ana.details(person).unwrap();
    assert_eq!(after.their_drop, said.contents.drop);
    assert!(!after.their_nearby.contains(&high));
    assert!(before.drops.last() != after.drops.last() && before.nearby.last() != after.nearby.last());
    assert!(ana.people().reachable().contains_key(&person));
}

/// Sam lost a device, so what it knew about Ana's drop must not be used for long.
#[test]
fn a_person_who_removed_a_device_gets_new_keys() {
    let (mut ana, mut sam) = (anas(), sam());
    meet(&mut ana[0], &mut sam, 200);
    let person = sam.log.id();
    let before = ana[0].details(person).unwrap();
    let mut log = sam.log.clone();
    remove(&mut log, 11, 14);
    let known = sam.clone();
    sam.learn(&log);
    let details = known.details(ana[0].log.id()).unwrap();
    assert_eq!(details.name.as_str(), "Ana");
    let said = note(&sam, &ana[0], |_| {});
    ana[0].change(300, |people| people.take_note(person, &said, &[], 300, &mut rng()));
    let after = ana[0].details(person).unwrap();
    assert_ne!(before.drops.last(), after.drops.last());
    assert_ne!(before.nearby.last(), after.nearby.last());
    let people = ana[0].people().people();
    assert_eq!(people.get(&person).unwrap().details.as_ref().unwrap().log.settled(), Some(&log));
}

/// Somebody has Ana's Mac, unlocked. It signs details without asking for anybody's presence.
fn forged(thief: &Owned, person: EntryHash, change: impl FnOnce(&mut Details)) -> Vec<u8> {
    let one = thief.people().people().get(&person).unwrap().clone();
    let known = one.details.unwrap();
    let mut details = known.details.content().clone();
    change(&mut details);
    let part = details_part(thief.log.id(), person, Number::new(known.details.number().get() + 1).unwrap(), id(thief.key), details);
    let signature = sign(thief.key, part.signed_bytes());
    let new = Person { standing: one.standing, details: Some(KnownPerson { details: part.with_signature(signature), log: known.log }) };
    let secrets = thief.keeper().secrets;
    seal_people(&People::new(None, [(person, new)]), secrets.last().unwrap(), secrets.len() - 1, &mut rng()).unwrap()
}

#[test]
fn a_stolen_device_cannot_spoil_the_list_for_good() {
    let highest = u64::from(u32::MAX);
    for (number, is_possible) in [(1000 << 32 | 5, false), (u64::MAX, false), (1 << 32 | 1, false), (highest, true)] {
        let (mut ana, mut sam) = (anas(), sam());
        let person = sam.log.id();
        meet(&mut ana[0], &mut sam, 200);
        settle(&mut ana, 210);
        let before = ana[0].details(person).unwrap();
        let list = forged(&ana[1], person, |details| details.nearby.last_mut().unwrap().key.number = Number::new(number).unwrap());
        ana[0].take(&list, 220);
        assert_eq!(ana[0].details(person).unwrap() != before, is_possible, "{number:x}");

        let mut log = ana[0].log.clone();
        remove(&mut log, ANA[0], ANA[1]);
        ana.remove(1);
        ana.iter_mut().for_each(|device| device.learn(&log));
        ana[0].change(300, |_| Ok(()));
        let numbers: Vec<_> = ana[0].details(person).unwrap().nearby.iter().map(|made| made.key.number).collect();
        assert!(numbers.is_sorted() && numbers.last().unwrap().removals() == 1, "{numbers:?}");
        // The other one can read it.
        settle(&mut ana, 310);
        assert_same(&ana);
        assert!(ana[1].details(person).is_some());
    }
}

#[test]
fn what_a_stolen_device_said_about_a_person_ends_with_its_removal() {
    // The second one is a number that Sam's devices could have used.
    for number in [u64::MAX, u64::from(u32::MAX)] {
        let (mut ana, mut sam) = (anas(), sam());
        let person = sam.log.id();
        meet(&mut ana[0], &mut sam, 200);
        settle(&mut ana, 210);
        let thiefs = DropAt { relay: Some("https://thief.example".into()), seed: DropSeed([66; 32]) };
        let list = forged(&ana[1], person, |details| {
            details.their_drop = thiefs.clone();
            details.their_nearby = vec![NumberedKey { number: Number::new(number).unwrap(), key: NearbyKey([66; 32]) }];
        });
        ana[0].take(&list, 220);
        assert_eq!(ana[0].details(person).unwrap().their_drop, thiefs);

        let mut log = ana[0].log.clone();
        remove(&mut log, ANA[0], ANA[1]);
        ana[0].learn(&log);
        ana[0].change(300, |_| Ok(()));
        let new_key = ana[0].details(person).unwrap().nearby.last().unwrap().key.number;
        // Sam wrote this one before he heard from Ana, and the next one after.
        let mut take = |number, seen| {
            let said = note(&sam, &ana[0], |note| (note.number, note.time, note.seen_nearby) = (number, 1000 + number, seen));
            ana[0].change(400, |people| people.take_note(person, &said, &[], 400, &mut rng()));
            ana[0].details(person).unwrap()
        };
        assert_eq!(take(8, None).their_drop, thiefs);
        let details = take(9, Some(new_key));
        let sams = sam.details(ana[0].log.id()).unwrap();
        assert_eq!(details.their_drop.seed, sams.drops.last().unwrap().seed);
        assert_eq!(details.their_nearby, [sams.nearby.last().unwrap().key.clone()]);
    }
}

#[test]
fn a_persons_limited_device_cannot_move_their_drop() {
    let (mut ana, mut sam) = (anas(), sam());
    let person = sam.log.id();
    meet(&mut ana[0], &mut sam, 200);
    let before = ana[0].details(person).unwrap();
    let limit = Policy { may_send: false, may_receive: false, ..Policy::UNRESTRICTED };
    let mut limited = sam.clone();
    limited.key = 14;
    append(&mut limited.log, Change::SetPolicy { device: id(14), policy: limit }, &[11]);
    let said = note(&limited, &ana[0], |note| {
        note.drop.relay = Some("https://thief.example".into());
        note.nearby = NumberedKey { number: Number::new(note.nearby.number.get() + 5).unwrap(), key: NearbyKey([66; 32]) };
    });
    ana[0].change(300, |people| people.take_note(person, &said, &[], 300, &mut rng()));
    let after = ana[0].details(person).unwrap();
    assert_eq!((after.their_drop, after.their_nearby), (before.their_drop, before.their_nearby));
}
