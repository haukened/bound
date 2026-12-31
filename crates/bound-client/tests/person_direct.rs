//! Notes that two people's devices tell each other over a direct connection, and offers that come after.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::Offer;
use common::{owners::*, *};

const DAY: u64 = 24 * 60 * 60;
const START: u64 = 1_000_000;

/// Ana's phone and Sam's phone, who added each other. Both also have a Mac.
fn friends() -> (Owned, Owned) {
    let mut ana = Owned::all(&[1, 4], &log_of(&[1, 4], 0), "Ana").remove(0);
    let mut sam = Owned::all(&[11, 14], &log_of(&[11, 14], 50), "Sam").remove(0);
    meet(&mut ana, &mut sam, START);
    (ana, sam)
}
/// Writes a note for the other device, and saves what goes with it.
fn write(from: &mut Owned, to: &Owned, now: u64) -> DirectNote {
    let mut people = from.people();
    people.renew(now, &mut rng()).unwrap();
    let made = from.store.person_prekeys(to.log.id()).unwrap();
    let note = people.write_note((to.log.id(), id(to.key)), &made, now, &mut rng()).unwrap();
    people.save_with(&mut from.store, Some(&note.exchanged), &mut rng()).unwrap();
    note
}
/// Whether it was new.
fn hear(to: &mut Owned, from: &Owned, log: Option<&IdentityLog>, signed: &[u8], now: u64) -> Result<bool, Refused> {
    let mut people = to.people();
    people.renew(now, &mut rng()).unwrap();
    let person = from.log.id();
    let last = to.store.last_notes(person).unwrap();
    let heard = people.hear((person, id(from.key)), log, signed, &last, now, &mut rng())?;
    if let Some(heard) = &heard {
        people.save_with(&mut to.store, Some(heard), &mut rng()).unwrap();
    }
    Ok(heard.is_some())
}
/// How many batches and fallbacks for this person a device has made.
fn made(by: &Owned, person: &Owned) -> (usize, usize) {
    let all = by.store.person_prekeys(person.log.id()).unwrap();
    let fallbacks = all.iter().filter(|prekey| prekey.sender.is_none()).count();
    ((all.len() - fallbacks) / BATCH_PREKEYS_FOR_PERSON, fallbacks)
}

#[test]
fn prekeys_are_refilled_when_few_are_left_or_they_are_old() {
    let (mut ana, mut sam) = friends();
    assert_eq!(made(&ana, &sam), (1, 1));
    let note = write(&mut ana, &sam, START + 10);
    assert_eq!(made(&ana, &sam), (1, 1), "there are enough");
    assert_eq!(hear(&mut sam, &ana, None, &note.signed, START + 10), Ok(true));
    assert_eq!(hear(&mut sam, &ana, None, &note.signed, START + 11), Ok(false), "the same again");

    let one_time: Vec<_> = ana.store.person_prekeys(sam.log.id()).unwrap().into_iter().filter(|prekey| prekey.sender.is_some()).collect();
    for prekey in &one_time[5..] {
        ana.store.destroy_person_prekey(sam.log.id(), prekey.id).unwrap();
    }
    write(&mut ana, &sam, START + 20);
    assert_eq!(ana.store.person_prekeys(sam.log.id()).unwrap().len(), 5 + 1);
    ana.store.destroy_person_prekey(sam.log.id(), one_time[0].id).unwrap();
    let note = write(&mut ana, &sam, START + 30);
    assert_eq!(ana.store.person_prekeys(sam.log.id()).unwrap().len(), 4 + BATCH_PREKEYS_FOR_PERSON + 1);
    assert_eq!(hear(&mut sam, &ana, None, &note.signed, START + 30), Ok(true));
    // Of what Sam got, Ana can open what she still has.
    let mut opened = 0;
    while let Some(prekey) = sam.store.take_prekey(id(1), 0).unwrap() {
        if let Some(sealed) = ana.store.person_prekey(sam.log.id(), prekey.id()).unwrap() {
            assert_eq!(ana.people().open_prekey(sam.log.id(), &sealed).unwrap().public().unwrap(), prekey);
            opened += 1;
        }
    }
    assert_eq!(opened, 4 + BATCH_PREKEYS_FOR_PERSON);

    // The fallback lasts a week, and one-time prekeys a month.
    let note = write(&mut ana, &sam, START + 8 * DAY);
    assert_eq!(made(&ana, &sam).1, 2);
    assert_eq!(hear(&mut sam, &ana, None, &note.signed, START + 8 * DAY), Ok(true));
    assert_eq!(sam.details(ana.log.id()).unwrap().their_fallbacks[0].fallback.time, START + 8 * DAY);
    let before = ana.store.person_prekeys(sam.log.id()).unwrap().len();
    write(&mut ana, &sam, START + 31 * DAY);
    assert_eq!(ana.store.person_prekeys(sam.log.id()).unwrap().len(), before + BATCH_PREKEYS_FOR_PERSON + 1);
}

#[test]
fn a_note_only_counts_from_the_device_that_brings_it() {
    let (mut ana, sam) = friends();
    let note = write(&mut ana, &sam, START + 10);
    let refuses = |to: &mut Owned, from: &Owned, log, signed: &[u8]| assert_eq!(hear(to, from, log, signed, START + 10), Err(Refused));

    // Ana's Mac, or a stranger, with the note of Ana's phone.
    refuses(&mut sam.clone(), &Owned::new(4, &ana.log), None, &note.signed);
    let kim = Owned::all(&[21], &log_of(&[21], 90), "Kim").remove(0);
    refuses(&mut sam.clone(), &kim, None, &note.signed);
    // Somebody else's log before the note.
    refuses(&mut sam.clone(), &ana, Some(&kim.log), &note.signed);
    assert_eq!(hear(&mut sam.clone(), &ana, Some(&ana.log), &note.signed, START + 10), Ok(true));
    // A note for Sam that Sam's phone plays back, and one that was changed.
    refuses(&mut ana.clone(), &sam, None, &note.signed);
    let mut changed = note.signed.clone();
    changed[40] ^= 1;
    refuses(&mut sam.clone(), &ana, None, &changed);
}

#[test]
fn a_new_device_brings_its_log_first() {
    let (ana, mut sam) = friends();
    let mut log = ana.log.clone();
    add_device(&mut log, 1, 7);
    let mut ipad = Owned::new(7, &log);
    ipad.take(&ana.sealed(), START);
    let note = write(&mut ipad, &sam, START + 10);
    // The note has the log in it, but the one before it does no harm.
    assert_eq!(hear(&mut sam.clone(), &ipad, None, &note.signed, START + 10), Ok(true));
    assert_eq!(hear(&mut sam, &ipad, Some(&log), &note.signed, START + 10), Ok(true));
    assert_eq!(sam.people().reachable()[&ana.log.id()].log.as_ref(), Some(&log));
    assert!(sam.store.take_prekey(id(7), 0).unwrap().is_some());
}

#[test]
fn nobody_with_two_histories_or_who_was_removed_is_reachable() {
    let (mut ana, sam) = friends();
    let person = sam.log.id();
    assert_eq!(ana.people().reachable().keys().collect::<Vec<_>>(), [&person]);
    // Sam's phone removed the Mac, and the Mac the phone. Ana hears from both.
    for (by, removed) in [(11, 14), (14, 11)] {
        let mut one = if by == sam.key { sam.clone() } else { Owned::new(by, &sam.log) };
        one.take(&sam.sealed(), START);
        let mut log = sam.log.clone();
        remove(&mut log, by, removed);
        one.learn(&log);
        if by != sam.key {
            // Its owner agrees again to whom the other had added.
            one.approve_again(START + 5);
        }
        let note = write(&mut one, &ana, START + 10);
        assert_eq!(hear(&mut ana, &one, None, &note.signed, START + 10), Ok(true));
    }
    assert!(ana.people().reachable().is_empty());
    assert!(ana.people().write_note((person, id(11)), &[], START + 20, &mut rng()).is_err());

    let (mut ana, sam) = friends();
    let note = write(&mut sam.clone(), &ana, START + 10);
    ana.change(START + 20, |people| people.remove(person, START + 20));
    assert!(ana.people().reachable().is_empty());
    assert_eq!(hear(&mut ana, &sam, None, &note.signed, START + 30), Err(Refused));
}

#[test]
fn an_offer_from_a_person_must_name_a_drop_that_only_they_have() {
    let (ana, sam) = friends();
    let drops = ana.people().reachable()[&sam.log.id()].drops();
    let offer = |sender: Sender, recipient, device| {
        let preamble = Preamble {
            transfer: TransferId([1; 16]),
            sender,
            recipient,
            expires_at: START,
            payload_bytes: 16,
            manifest_bytes: 5,
            part_bytes: 1024.try_into().unwrap(),
        };
        Offer { preamble, keys: vec![WrappedKey { device, prekey: PrekeyId([4; 16]), sealed: vec![9; 2370] }], manifest: vec![0; 5] }
    };
    let decide =
        |log: &IdentityLog, from, offer: &Offer, state, now| on_person_offer(&ana.log, id(1), (log, Some(id(from))), &drops, offer, state, now);
    let right = offer(Sender::Drop(drops[0]), ana.log.id(), id(1));
    assert_eq!(decide(&sam.log, 11, &right, None, 10), OnOffer::Open);
    assert_eq!(decide(&sam.log, 11, &right, Some(TransferState::Declined), START + DAY), OnOffer::Repeat);
    assert_eq!(decide(&sam.log, 11, &right, None, START + DAY), OnOffer::Ignore, "too late");
    let mut after = sam.log.clone();
    remove(&mut after, 14, 11);
    assert_eq!(decide(&after, 11, &right, None, 10), OnOffer::Ignore, "a removed device");
    for wrong in [
        offer(Sender::Drop(DropId([7; 32])), ana.log.id(), id(1)),
        offer(id(11).into(), ana.log.id(), id(1)),
        offer(Sender::Drop(drops[0]), sam.log.id(), id(1)),
        offer(Sender::Drop(drops[0]), ana.log.id(), id(4)),
    ] {
        assert_eq!(decide(&sam.log, 11, &wrong, None, 10), OnOffer::Ignore);
    }
}
