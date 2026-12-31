//! Notes left at a relay, and the list of people that only the relay still has.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use bound_client::*;
use bound_domain::*;
use common::{owners::*, *};
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};

const DAY: u64 = 24 * 60 * 60;
const START: u64 = 1_000_000;

fn friends() -> (Vec<Owned>, Vec<Owned>) {
    let mut ana = Owned::all(&[1, 4], &log_of(&[1, 4], 0), "Ana");
    let mut sam = Owned::all(&[11, 14], &log_of(&[11, 14], 50), "Sam");
    meet(&mut ana[0], &mut sam[0], START);
    exchange(&mut ana, 0, 1, START);
    exchange(&mut sam, 0, 1, START);
    (ana, sam)
}
/// Leaves a note at this owner's newest drop for somebody, unless there's nothing new since the last.
fn leave(from: &mut Owned, to: &Owned, before: Option<[u8; 32]>, now: u64) -> Option<(DropId, RelayNote)> {
    let mut people = from.people();
    people.renew(now, &mut rng()).unwrap();
    let drop = *people.reachable()[&to.log.id()].drops().last().unwrap();
    let made = from.store.person_prekeys(to.log.id()).unwrap();
    let note = people.write_for_relay((to.log.id(), drop), &made, before, now, &mut rng()).unwrap()?;
    people.save_with(&mut from.store, Some(&note.exchanged), &mut rng()).unwrap();
    Some((drop, note))
}
/// What this device's hardware key finds in the note.
fn open(sealed: &[u8], drop: DropId, reader: u8) -> Option<Vec<u8>> {
    type Kem = DhP256HkdfSha256;
    let sealed = decode_sealed_note(sealed).unwrap();
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[reader + 1; 32]).unwrap();
    let key = sealed.keys.iter().find_map(|one| {
        let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(&one[..65]).unwrap();
        let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &share, NOTE_INFO).unwrap();
        receiver.open(&one[65..], &drop.0).ok()
    })?;
    open_note(&sealed, &key).ok()
}
/// Whether it said anything.
fn read(to: &mut Owned, from: &Owned, signed: &[u8], now: u64) -> Result<bool, Refused> {
    let mut people = to.people();
    let last = to.store.last_notes(from.log.id()).unwrap();
    let heard = people.hear_from_relay(from.log.id(), signed, &last, now, &mut rng())?;
    if let Some(heard) = &heard {
        people.save_with(&mut to.store, Some(heard), &mut rng()).unwrap();
    }
    Ok(heard.is_some())
}
fn prekeys_from(from: &Owned, at: &Owned) -> u64 {
    at.store.prekeys_left(id(from.key)).unwrap().one_time
}

#[test]
fn every_device_of_a_person_can_read_a_note_at_a_relay() {
    let (mut ana, mut sam) = friends();
    let (drop, note) = leave(&mut ana[1], &sam[0], None, START + 10).unwrap();
    for one in &mut sam {
        let signed = open(&note.sealed, drop, one.key).unwrap();
        assert_eq!(prekeys_from(&ana[1], one), 0);
        assert_eq!(read(one, &ana[1], &signed, START + 11), Ok(true));
        assert_eq!(read(one, &ana[1], &signed, START + 11), Ok(false), "the same again");
        assert_eq!(prekeys_from(&ana[1], one), BATCH_PREKEYS_FOR_PERSON as u64);
    }
    assert!(open(&note.sealed, drop, 21).is_none() && open(&note.sealed, DropId([1; 32]), 11).is_none());
    // Somebody else can't pass it off as their own.
    let signed = open(&note.sealed, drop, 11).unwrap();
    assert_eq!(ana[0].clone().people().hear_from_relay(sam[0].log.id(), &signed, &[], START, &mut rng()).err(), Some(Refused));
}

#[test]
fn a_new_note_is_only_left_if_it_says_something_new() {
    let (mut ana, sam) = friends();
    let (_, first) = leave(&mut ana[0], &sam[0], None, START + 10).unwrap();
    assert!(leave(&mut ana[0], &sam[0], Some(first.said), START + 20).is_none());
    assert!(leave(&mut ana[0], &sam[0], Some(first.said), START + 8 * DAY).is_some(), "the fallback is a week old");

    // Sam's Mac used up most of what it had.
    let (person, mac) = (sam[0].log.id(), id(sam[1].key));
    let theirs: Vec<_> = ana[0].store.person_prekeys(person).unwrap().into_iter().filter(|prekey| prekey.sender == Some(mac)).collect();
    for used in &theirs[4..] {
        ana[0].store.destroy_person_prekey(person, used.id).unwrap();
    }
    assert!(leave(&mut ana[0], &sam[0], Some(first.said), START + 20).is_some());

    let (_, before) = leave(&mut ana[0], &sam[0], None, START + 30).unwrap();
    ana[0].change(START + 30, |people| people.set_own_name(name("Anna")));
    let (_, after) = leave(&mut ana[0], &sam[0], Some(before.said), START + 40).unwrap();
    assert_ne!(before.said, after.said);
}

/// The note at the relay is read only after a direct one that was written later.
#[test]
fn an_older_note_still_brings_its_prekeys() {
    let (mut ana, mut sam) = friends();
    let (drop, note) = leave(&mut ana[1], &sam[0], None, START + 10).unwrap();
    ana[1].change(START + 20, |people| people.set_own_name(name("Anna")));
    let direct = {
        let people = ana[1].people();
        let made = ana[1].store.person_prekeys(sam[0].log.id()).unwrap();
        let note = people.write_note((sam[0].log.id(), id(11)), &made, START + 20, &mut rng()).unwrap();
        ana[1].people().save_with(&mut ana[1].store, Some(&note.exchanged), &mut rng()).unwrap();
        note
    };
    let last = sam[0].store.last_notes(ana[0].log.id()).unwrap();
    let mut people = sam[0].people();
    let heard = people.hear((ana[0].log.id(), id(4)), None, &direct.signed, &last, START + 20, &mut rng()).unwrap().unwrap();
    people.save_with(&mut sam[0].store, Some(&heard), &mut rng()).unwrap();
    assert_eq!(prekeys_from(&ana[1], &sam[0]), 0, "Ana's Mac counts those in the first note");

    let signed = open(&note.sealed, drop, 11).unwrap();
    assert_eq!(read(&mut sam[0], &ana[1], &signed, START + 30), Ok(true));
    assert_eq!(prekeys_from(&ana[1], &sam[0]), BATCH_PREKEYS_FOR_PERSON as u64);
    let last = sam[0].store.last_notes(ana[0].log.id()).unwrap();
    let last = last.iter().find(|note| note.device == id(4)).unwrap();
    assert_eq!((last.name.as_str(), last.time), ("Anna", START + 20), "and nothing else");
}

#[test]
fn a_new_device_gets_everybody_from_a_list_of_before_the_last_removal() {
    let (ana, sam) = friends();
    let (kim, person) = (Owned::all(&[21], &log_of(&[21], 90), "Kim").remove(0), sam[0].log.id());
    let at_relay = ana[1].sealed();
    // The new device was let in, and removed the others before it asked the relay.
    let mut log = ana[0].log.clone();
    add_device(&mut log, 1, 7);
    let mut new = Owned::new(7, &log);
    assert!(!new.people().take_older(&at_relay), "it's of now");
    for lost in [1, 4] {
        remove(&mut log, 7, lost);
    }
    new.learn(&log);
    assert!(new.people().open(&at_relay).is_err());
    assert!(new.change(START + 10, |people| Ok(people.take_older(&at_relay))));
    assert!(!new.people().take_older(&at_relay), "nothing new");
    new.change(START + 10, |_| Ok(()));
    assert_eq!((new.people().to_approve(), new.names()), (vec![person], vec![]));
    new.approve_again(START + 11);
    assert_eq!(new.names(), ["Sam"]);
    assert_ne!(new.details(person).unwrap().drops.last(), ana[0].details(person).unwrap().drops.last(), "new keys");
    assert_eq!(new.people().people().own_name().unwrap().content(), &name("Ana"));

    // Nobody else's list, and nobody comes back whom this owner removed.
    assert!(!new.people().take_older(&kim.sealed()));
    new.change(START + 12, |people| people.remove(person, START + 12));
    assert!(!new.people().take_older(&at_relay));
}

/// Ana's new phone, which came with her recovery words and removed these.
fn recovered(before: &IdentityLog, lost: &[u8]) -> Owned {
    // `log_of` counts from here.
    let recovery = RecoveryKey::new(&mut Counting(0));
    let (pending, _) = recover(before, &recovery, &device(7), &name("New phone"), START, &mut rng()).unwrap();
    let signature = sign(9, pending.to_sign());
    let mut log = pending.finish(signature).unwrap();
    for lost in lost {
        remove(&mut log, 7, *lost);
    }
    Owned::new(7, &log)
}
/// What the relay has arrives. Returns whether the owner is asked about it.
fn arrives(at: &mut Owned, list: &[u8], now: u64) -> bool {
    at.change(now, |people| {
        match people.open(list) {
            Ok(theirs) => drop(people.merge(theirs, now, &mut rng())?),
            Err(_) => drop(people.take_older(list)),
        }
        people.ask_to_check();
        Ok(())
    });
    at.people().needs_check()
}
fn everybody(at: &Owned) -> Vec<EntryHash> {
    let people = at.people();
    people.everybody().iter().filter(|(_, person)| person.standing.content().added).map(|(id, _)| *id).collect()
}

#[test]
fn after_a_recovery_people_wait_until_the_owner_looked_through_them() {
    let (mut ana, mut sam) = friends();
    let mut kim = Owned::all(&[21], &log_of(&[21], 90), "Kim").remove(0);
    meet(&mut ana[0], &mut kim, START);
    let (sams, kims) = (sam[0].log.id(), kim.log.id());
    let at_relay = ana[0].sealed();
    let mut new = recovered(&ana[0].log, &[1, 4]);
    assert!(!new.people().needs_check());
    assert!(arrives(&mut new, &at_relay, START + 10));
    assert_eq!(everybody(&new).len(), 2);

    // Approving them isn't the answer.
    new.approve_again(START + 11);
    let people = new.people();
    assert!(people.needs_check() && people.to_approve().is_empty());
    assert!(people.reachable().is_empty() && people.listened_to().is_empty());
    assert!(people.write_note((sams, id(11)), &[], START + 12, &mut rng()).is_err());
    assert_eq!(people.people().iter().count(), 2, "the owner's other devices get them");
    // Sam still has Ana's first phone, and a note from him isn't read here.
    let (_, note) = leave(&mut sam[0], &ana[0], None, START + 12).unwrap();
    let signed = open(&note.sealed, *sam[0].people().reachable()[&ana[0].log.id()].drops().last().unwrap(), 1).unwrap();
    assert_eq!(read(&mut new, &sam[0], &signed, START + 13), Err(Refused));

    assert_eq!(new.people().checked(&[sams]), Err(Refused), "Kim wasn't shown");
    new.change(START + 14, |people| people.remove(kims, START + 14));
    assert!(new.people().needs_check());
    new.change(START + 15, |people| people.checked(&[sams]));
    assert_eq!((new.people().needs_check(), new.names()), (false, vec!["Sam".into()]));
    assert_eq!(new.people().reachable().len(), 1);
    assert_eq!(read(&mut new, &sam[0], &signed, START + 16), Ok(true));
    // Nobody is asked again, and Kim stays away.
    assert!(!arrives(&mut new, &at_relay, START + 17));
    assert_eq!(everybody(&new), [sams]);
}

#[test]
fn another_device_can_remove_people_while_the_owner_is_asked() {
    let (mut ana, sam) = friends();
    let mut kim = Owned::all(&[21], &log_of(&[21], 90), "Kim").remove(0);
    meet(&mut ana[1], &mut kim, START);
    let mut new = recovered(&ana[0].log, &[1]);
    ana[1].learn(&new.log);
    // The lost phone had added Sam.
    ana[1].approve_again(START + 1);
    assert!(arrives(&mut new, &ana[1].sealed(), START + 2));
    ana[1].change(START + 3, |people| people.remove(kim.log.id(), START + 3));
    assert!(new.take(&ana[1].sealed(), START + 4));
    assert_eq!((new.people().needs_check(), everybody(&new)), (true, vec![sam[0].log.id()]));
    // With nobody left, there's nothing to ask.
    new.change(START + 5, |people| people.remove(sam[0].log.id(), START + 5));
    assert!(!new.people().needs_check());
}

#[test]
fn only_a_recovery_with_earlier_people_leads_to_the_question() {
    let (ana, _) = friends();
    let mut kim = Owned::all(&[21], &log_of(&[21], 90), "Kim").remove(0);
    let at_relay = ana[0].sealed();
    let mut log = ana[0].log.clone();
    add_device(&mut log, 1, 7);
    assert!(!arrives(&mut Owned::new(7, &log), &at_relay, START), "added by another device");

    // A list with nobody, and somebody whom the new phone added itself.
    let mut new = recovered(&ana[0].log, &[1, 4]);
    let nobody = Owned::all(&[1], &log_of(&[1, 4], 0), "Ana").remove(0).sealed();
    assert!(!arrives(&mut new, &nobody, START + 1));
    meet(&mut new, &mut kim, START + 2);
    assert!(!arrives(&mut new, &nobody, START + 3));
    assert_eq!((new.names(), new.people().reachable().len()), (vec!["Kim".into()], 1));
    // The relay had more after all.
    assert!(arrives(&mut new, &at_relay, START + 4));
}

#[test]
fn the_drop_of_a_file_is_kept_encrypted() {
    let (ana, sam) = friends();
    let keeper = ana[0].keeper();
    let transfer = TransferId([1; 16]);
    for relay in [None, Some("https://relay.example".to_string())] {
        let to = DropAt { relay, seed: DropSeed([5; 32]) };
        let sealed = keeper.seal_sent_to(transfer, &to, &mut rng()).unwrap();
        assert_eq!(keeper.open_sent_to(transfer, &sealed), Ok(to));
        assert!(!sealed.sealed.windows(5).any(|part| part == b"relay" || part == [5; 5]));
        assert_eq!(keeper.open_sent_to(TransferId([2; 16]), &sealed), Err(Refused));
        assert_eq!(sam[0].keeper().open_sent_to(transfer, &sealed), Err(Refused));
    }
}
