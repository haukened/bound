//! What other people can do at a relay, each through the drop they were given.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, dead_code)]

mod common;
use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use common::*;
use sha2::{Digest as _, Sha256};

const DAY: u64 = 86400;
/// The drops in these tests.
const ANA: u8 = 100;
const BEN: u8 = 101;

fn visitor(drop: u8) -> Visitor {
    Visitor { drop: drop_id(drop) }
}
fn make(relay: &mut Tested, session: &Session, drop: u8) -> Result<(), Refusal> {
    relay.make_drop(session, drop_id(drop), &encode_new_drop(&public(drop)))
}
fn slot(n: u8) -> NoteSlot {
    NoteSlot([n; 16])
}

/// A relay with devices 1 to 3 of one owner, who made drops for two people.
fn with_people(limits: Limits) -> (Tested, Disk, IdentityLog, [Session; 3]) {
    let log = enroll(&two_devices(), 3, Policy::UNRESTRICTED);
    let (mut relay, disk, one, two) = with_identity(&log, limits);
    make(&mut relay, &one, ANA).unwrap();
    make(&mut relay, &one, BEN).unwrap();
    (relay, disk, log, [one, two, Session { device: id(3), ..one }])
}

#[test]
fn a_person_sends_a_file_and_hears_what_became_of_it() {
    let (mut relay, disk, log, [one, two, _]) = with_people(limits());
    let file = Upload::from_person(&log, 7, 130 * MIB, ANA, &[2]);
    let ana = visitor(ANA);
    assert_eq!(file.send(&mut relay, &disk, 1, NOW), Ok(Saved::Partly));
    assert_eq!(file.arrive(&mut relay, 1, NOW), Ok(Arrival::Known));
    assert_eq!(relay.status(&ana, file.id(), NOW), Ok(RelayStatus::Uploading(vec![0, 2, 3])));
    file.send(&mut relay, &disk, 0, NOW).unwrap();
    file.send(&mut relay, &disk, 3, NOW).unwrap();
    assert_eq!(file.send(&mut relay, &disk, 2, NOW), Ok(Saved::Stored));

    let (inbox, _) = relay.inbox_with_people(&two, 0, NOW).unwrap();
    assert_eq!((inbox.waiting, inbox.newest), (vec![file.id()], 1));
    let (theirs, _) = relay.inbox_with_people(&one, 0, NOW).unwrap();
    assert!(theirs.waiting.is_empty(), "it's only for device 2");
    // An app that doesn't know about people couldn't read it.
    let old = relay.inbox(&two, 0, NOW).unwrap();
    assert_eq!((old.waiting, old.newest), (vec![], 0));

    let before = relay.drop_status(&(&ana).into(), ana.drop, 0).unwrap();
    assert_eq!(before.over, 0);
    relay.claim(&two, file.id(), false, NOW).unwrap();
    assert_eq!(relay.status(&ana, file.id(), NOW), Ok(RelayStatus::Claimed));
    assert_eq!(relay.cancel(&ana, file.id(), NOW), Err(Refusal::Conflict), "too late");
    let receipt = file.receipt(Outcome::Delivered, 2);
    assert_eq!(relay.answer(&two, file.id(), &receipt, NOW), Ok(Some(Outcome::Delivered)));
    assert_eq!(relay.status(&ana, file.id(), NOW), Ok(RelayStatus::Answered(receipt)));
    let after = relay.drop_status(&(&ana).into(), ana.drop, before.newest).unwrap();
    assert!(after.over == 1 && after.newest > before.newest);

    let second = Upload::from_person(&log, 8, MIB, ANA, &[2]);
    second.send_all(&mut relay, &disk);
    assert_eq!(relay.cancel(&ana, second.id(), NOW), Ok(true));
    assert_eq!(relay.offer(&two, second.id(), NOW), Err(Refusal::Gone));
    assert!(disk.0.borrow().1.is_empty());
}

#[test]
fn a_key_reaches_only_its_own_drop() {
    let (mut relay, disk, log, [one, two, _]) = with_people(limits());
    let (ana, ben) = (visitor(ANA), visitor(BEN));
    let file = Upload::from_person(&log, 7, MIB, ANA, &[2]);
    file.send_all(&mut relay, &disk);
    let own = Upload::new(&log, 8, MIB);
    own.send_all(&mut relay, &disk);

    // Files of others, and of the owner's devices.
    for id in [file.id(), own.id(), TransferId([9; 16])] {
        assert_eq!(relay.status(&ben, id, NOW), Err(Refusal::NotFound));
        assert_eq!(relay.cancel(&ben, id, NOW), Err(Refusal::NotFound));
    }
    assert_eq!(relay.status(&two, file.id(), NOW), Err(Refusal::NotFound), "the recipient didn't send it");
    assert_eq!(relay.status(&one, file.id(), NOW), Err(Refusal::NotFound));
    // The drop of another person.
    let ben = Side::Visitor(ben);
    assert_eq!(relay.drop_status(&ben, ana.drop, 0), Err(Refusal::NotFound));
    relay.leave_note(&(&one).into(), ana.drop, slot(1), b"for Ana", NOW).unwrap();
    assert_eq!(relay.read_note(&ben, ana.drop, slot(1)), Err(Refusal::NotFound));
    assert_eq!(relay.read_note(&ben, drop_id(BEN), slot(1)), Err(Refusal::NotFound));
    assert_eq!(relay.leave_note(&ben, ana.drop, slot(1), b"x", NOW), Err(Refusal::NotFound));

    // Parts that name another drop, identity or version than the one that signs.
    let part = file.part(1);
    let mut try_part = |part: &UploadPart, by: u8| relay.part_arrives(part.preamble.transfer, 1, &Upload::person_header(part, by), NOW);
    assert_eq!(try_part(&part, BEN), Err(Refusal::Unauthorized));
    assert_eq!(try_part(&Upload::from_person(&log, 7, MIB, 110, &[2]).part(1), 110), Err(Refusal::Unauthorized), "no such drop");
    let mut elsewhere = Upload::from_person(&log, 9, MIB, ANA, &[2]).part(1);
    elsewhere.preamble.recipient = EntryHash([5; 32]);
    assert_eq!(try_part(&elsewhere, ANA), Err(Refusal::Forbidden));
    let mut posing = own.part(1);
    posing.preamble.transfer = TransferId([9; 16]);
    assert_eq!(try_part(&posing, ANA), Err(Refusal::Unauthorized), "as device 1");
    posing.preamble.sender = DeviceId(drop_id(ANA).0).into();
    assert_eq!(try_part(&posing, ANA), Err(Refusal::Unauthorized), "as a device with the drop's ID");
    // The same transfer from two sides.
    let taken = Upload::from_person(&log, 7, MIB, BEN, &[2]);
    assert_eq!(taken.arrive(&mut relay, 1, NOW), Err(Refusal::Conflict));
}

#[test]
fn a_request_counts_once_here_and_now() {
    let (mut relay, ..) = with_people(limits());
    let path = "/v1/drops/x";
    let good = drop_proof(ANA, NOW, [1; 16], ("GET", path, b""));
    assert_eq!(relay.check_visitor(&good, "PUT", path, b"", NOW), Err(Refusal::Unauthorized));
    assert_eq!(relay.check_visitor(&good, "GET", "/v1/drops/y", b"", NOW), Err(Refusal::Unauthorized));
    assert_eq!(relay.check_visitor(&good, "GET", path, b"x", NOW), Err(Refusal::Unauthorized));
    assert_eq!((relay.may_visit(&good, NOW), relay.may_visit(&good, NOW + 301)), (Ok(Some(drop_id(ANA))), Ok(None)));
    assert_eq!(relay.check_visitor(&good, "GET", path, b"", NOW), Ok(visitor(ANA)));
    assert_eq!(relay.check_visitor(&good, "GET", path, b"", NOW + 1), Err(Refusal::Replayed));
    for time in [NOW - 301, NOW + 301] {
        let old = drop_proof(ANA, time, [2; 16], ("GET", path, b""));
        assert_eq!(relay.check_visitor(&old, "GET", path, b"", NOW), Err(Refusal::WrongTime));
    }
    let unknown = drop_proof(110, NOW, [2; 16], ("GET", path, b""));
    assert_eq!(relay.check_visitor(&unknown, "GET", path, b"", NOW), Err(Refusal::Unauthorized));
    assert_eq!(relay.may_visit(&unknown, NOW), Err(Refusal::Unauthorized));
    assert_eq!(relay.check_visitor(b"x", "GET", path, b"", NOW), Err(Refusal::Malformed));

    // For another relay, or signed with another drop's key.
    let caller = DropCaller { drop: drop_id(ANA), time: NOW, nonce: [3; 16] };
    let request = |relay| Request { relay, method: "GET", path, body: Sha256::digest(b"").into() };
    let other = encode_drop_caller(&caller, &sign_with(ANA, &drop_request_to_sign(&request("https://other.example"), &caller)));
    assert_eq!(relay.check_visitor(&other, "GET", path, b"", NOW), Err(Refusal::Unauthorized));
    let ben = encode_drop_caller(&caller, &sign_with(BEN, &drop_request_to_sign(&request(ADDRESS), &caller)));
    assert_eq!(relay.check_visitor(&ben, "GET", path, b"", NOW), Err(Refusal::Unauthorized));
    // It's not a device either.
    let log = two_devices();
    let posing = Caller { identity: log.id(), device: DeviceId(drop_id(ANA).0), time: NOW, nonce: [3; 16] };
    let posing = encode_caller(&posing, &sign_with(ANA, &request_to_sign(&request(ADDRESS), &posing)));
    assert_eq!(relay.check(&posing, "GET", path, b"", NOW), Err(Refusal::Unauthorized));
}

#[test]
fn a_deleted_drop_is_empty_and_says_so_for_30_days() {
    let (mut relay, disk, log, [one, two, _]) = with_people(limits());
    let [stored, unfinished, claimed] = [6, 7, 8].map(|n| Upload::from_person(&log, n, MIB, ANA, &[2]));
    let other = Upload::from_person(&log, 9, MIB, BEN, &[2]);
    for file in [&stored, &claimed, &other] {
        file.send_all(&mut relay, &disk);
    }
    unfinished.send(&mut relay, &disk, 0, NOW).unwrap();
    let Ok(Arrival::Read(late)) = unfinished.arrive(&mut relay, 1, NOW) else { panic!() };
    relay.claim(&two, claimed.id(), true, NOW).unwrap();
    let ana = visitor(ANA);
    relay.leave_note(&(&ana).into(), ana.drop, slot(1), b"hers", NOW).unwrap();
    relay.leave_note(&(&one).into(), ana.drop, slot(2), b"his", NOW).unwrap();

    // A stranger who is an owner here can't.
    relay.invite(&[2; 16], NOW).unwrap();
    let stranger = register(&mut relay, &started(9), 9, [2; 16], 1).unwrap();
    assert_eq!(relay.delete_drop(&stranger, ana.drop, NOW), Err(Refusal::NotFound));
    assert_eq!(make(&mut relay, &stranger, ANA), Err(Refusal::Conflict));
    assert_eq!(relay.drop_status(&(&stranger).into(), ana.drop, 0), Err(Refusal::NotFound));
    assert_eq!(relay.leave_note(&(&stranger).into(), ana.drop, slot(3), b"x", NOW), Err(Refusal::NotFound));

    assert_eq!(relay.delete_drop(&two, ana.drop, NOW), Ok(3));
    assert_eq!(relay.delete_drop(&two, ana.drop, NOW), Ok(0), "asked again");
    assert_eq!(disk.0.borrow().1, [other.id(); 2]);
    assert_eq!(relay.totals(NOW).unwrap().reserved_bytes, other.preamble.payload_bytes + MIB, "nor do notes take room");
    assert_eq!(relay.part_saved(&late, None, NOW), Err(Refusal::Gone));
    assert_eq!(relay.payload(&two, claimed.id(), NOW), Err(Refusal::Gone));
    assert_eq!(relay.inbox_with_people(&two, 0, NOW).unwrap().0.waiting, [other.id()]);
    assert_eq!(relay.drop_status(&(&one).into(), ana.drop, 0), Err(Refusal::Gone));
    assert_eq!(make(&mut relay, &one, ANA), Err(Refusal::Gone), "it can't come back");

    let request = drop_proof(ANA, NOW, [1; 16], ("GET", "/", b""));
    let refused = |relay: &mut Tested, now, why| {
        assert_eq!(relay.may_visit(&request, now), Err(why));
        assert_eq!(relay.check_visitor(&request, "GET", "/", b"", now), Err(why));
        assert_eq!(relay.status(&ana, stored.id(), now), Err(why));
        assert_eq!(relay.drop_status(&(&ana).into(), ana.drop, 0), Err(why));
        assert_eq!(Upload::from_person(&log, 10, MIB, ANA, &[2]).arrive(relay, 0, now), Err(why));
        assert_eq!(stored.arrive(relay, 1, now), Err(why));
    };
    refused(&mut relay, NOW, Refusal::Removed);
    // Whoever only knows the ID doesn't learn more by signing something.
    assert_eq!(relay.part_arrives(stored.id(), 1, &Upload::person_header(&stored.part(1), BEN), NOW), Err(Refusal::Unauthorized));
    relay.clean_up(NOW + 30 * DAY).unwrap();
    refused(&mut relay, NOW + 30 * DAY, Refusal::Removed);
    relay.clean_up(NOW + 30 * DAY + 1).unwrap();
    refused(&mut relay, NOW + 30 * DAY + 1, Refusal::Unauthorized);
}

#[test]
fn devices_that_may_not_receive_are_left_out() {
    let all = Policy::UNRESTRICTED;
    let log = enroll(&enroll(&two_devices(), 3, all), 4, Policy { may_receive: false, ..all });
    let (mut relay, disk, one, _) = with_identity(&log, limits());
    make(&mut relay, &one, ANA).unwrap();
    let removed = revoke(&log, 2, Some(1));
    relay.add_entries(log.id(), &entries(&removed, log.entries().len())).unwrap();
    let three = Session { device: id(3), ..one };
    // Ana hasn't heard that device 2 is gone.
    let file = Upload::from_person(&log, 7, MIB, ANA, &[2, 3, 4, 9]);
    file.send_all(&mut relay, &disk);
    assert_eq!(relay.inbox_with_people(&three, 0, NOW).unwrap().0.waiting, [file.id()]);
    let none = Upload::from_person(&log, 8, MIB, ANA, &[2, 4]);
    assert_eq!(none.send(&mut relay, &disk, 0, NOW), Err(Refusal::Forbidden));
    let own = Upload::with_keys(Upload::new(&log, 9, MIB).preamble, &[3, 4]);
    assert_eq!(own.send(&mut relay, &disk, 0, NOW), Err(Refusal::Forbidden), "own devices know better");
    // The version of part 0 has to fit as well.
    let Ok(Arrival::Read(ticket)) = Upload::from_person(&log, 10, MIB, ANA, &[3]).arrive(&mut relay, 0, NOW) else { panic!() };
    assert_eq!(relay.part_saved(&ticket, Some(&Upload::to(&log, 10, MIB, 3).offer), NOW), Err(Refusal::Malformed));
}

#[test]
fn notes_go_both_ways() {
    let (mut relay, _, _, [one, two, _]) = with_people(limits());
    let (ana, ben) = (Side::from(&visitor(ANA)), Side::from(&visitor(BEN)));
    let (one, two_, drop) = (Side::from(&one), Side::from(&two), drop_id(ANA));
    let notes = |relay: &Tested, side: &Side| relay.drop_status(side, drop, 0).unwrap().notes;
    relay.leave_note(&one, drop, slot(9), b"his", NOW).unwrap();
    relay.leave_note(&two_, drop, slot(1), b"his too", NOW).unwrap();
    // The same slot on the other side is another one.
    relay.leave_note(&ana, drop, slot(9), b"hers", NOW).unwrap();
    assert_eq!(notes(&relay, &ana), [(slot(1), NOW + 1), (slot(9), NOW)]);
    assert_eq!(notes(&relay, &one), [(slot(9), NOW + 2)]);
    assert_eq!(relay.read_note(&ana, drop, slot(9)).unwrap(), b"his");
    assert_eq!(relay.read_note(&two_, drop, slot(9)).unwrap(), b"hers");
    assert_eq!(relay.read_note(&two_, drop, slot(1)), Err(Refusal::NotFound), "it's an own one");
    assert_eq!(relay.inbox_with_people(&two, 0, NOW).unwrap().1.notes, [(drop, NOW + 2)]);

    relay.leave_note(&ana, drop, slot(9), b"newer", NOW + 50).unwrap();
    assert_eq!(relay.read_note(&one, drop, slot(9)).unwrap(), b"newer");
    assert_eq!(relay.inbox_with_people(&two, 0, NOW).unwrap().1.notes, [(drop, NOW + 50)]);
    assert_eq!(relay.drop_status(&one, drop, 0).unwrap().newest, NOW + 50);
    assert_eq!(relay.drop_status(&one, drop, NOW + 99).unwrap().newest, NOW + 99, "never lower than what the app knows");
    assert_eq!(relay.drop_status(&ben, drop_id(BEN), 0).unwrap().newest, 0, "nothing about the others");

    for n in 1..32 {
        relay.leave_note(&ana, drop, slot(100 + n), b"x", NOW).unwrap();
    }
    assert_eq!(relay.leave_note(&ana, drop, slot(99), b"x", NOW), Err(Refusal::TooMany));
    relay.leave_note(&ana, drop, slot(9), &vec![1; MAX_NOTE_BYTES], NOW).unwrap();
    relay.leave_note(&one, drop, slot(99), b"the other side has its own", NOW).unwrap();
    assert_eq!(relay.leave_note(&ana, drop, slot(9), &vec![1; MAX_NOTE_BYTES + 1], NOW), Err(Refusal::TooLarge));
    assert_eq!(relay.leave_note(&ana, drop, slot(9), b"", NOW), Err(Refusal::Malformed));
}

#[test]
fn drops_need_the_right_key_and_there_are_only_so_many() {
    let (mut relay, _, log, [one, ..]) = with_people(limits());
    assert_eq!(make(&mut relay, &one, ANA), Ok(()), "the first answer may be lost");
    assert_eq!(relay.make_drop(&one, drop_id(ANA), &encode_new_drop(&public(BEN))), Err(Refusal::Malformed));
    assert_eq!(relay.make_drop(&one, drop_id(ANA), b"x"), Err(Refusal::Malformed));
    let stranger = Session { identity: EntryHash([1; 32]), ..one };
    assert_eq!(make(&mut relay, &stranger, 102), Err(Refusal::Unauthorized));

    let many = |n: u16| {
        let mut seed = [1; 32];
        seed[..2].copy_from_slice(&n.to_be_bytes());
        let key = p256::ecdsa::SigningKey::from_slice(&seed).unwrap();
        PublicKey::from_compressed(key.verifying_key().to_sec1_point(true).as_bytes().try_into().unwrap()).unwrap()
    };
    for key in (2..1250).map(many) {
        relay.make_drop(&one, DropId::of(&key), &encode_new_drop(&key)).unwrap();
    }
    assert_eq!(make(&mut relay, &one, 102), Err(Refusal::TooMany));
    relay.delete_drop(&one, drop_id(ANA), NOW).unwrap();
    assert_eq!(make(&mut relay, &one, 102), Ok(()));
    relay.add_entries(log.id(), &entries(&revoke(&log, 1, Some(2)), log.entries().len())).unwrap();
    assert_eq!(make(&mut relay, &one, 102), Err(Refusal::Removed));
    assert_eq!(relay.delete_drop(&one, drop_id(102), NOW), Err(Refusal::Removed));
}

#[test]
fn nobody_replaces_a_list_they_havent_seen() {
    let (mut relay, _, log, [one, two, _]) = with_people(limits());
    let put = |relay: &mut Tested, session, previous: Option<&[u8]>, list: &[u8]| {
        let previous = previous.map(|list| Sha256::digest(list).into());
        relay.replace_people(session, &encode_people_update(&PeopleUpdate { previous, list: list.into() }))
    };
    assert_eq!(relay.people(&one), Ok(None));
    assert_eq!(relay.inbox_with_people(&one, 0, NOW).unwrap().1.list, None);
    assert_eq!(put(&mut relay, &one, Some(b"x"), b"first"), Err(Refusal::Conflict));
    put(&mut relay, &one, None, b"first").unwrap();
    assert_eq!(put(&mut relay, &two, None, b"other"), Err(Refusal::Conflict), "it didn't know");
    put(&mut relay, &two, Some(b"first"), b"second").unwrap();
    assert_eq!(put(&mut relay, &one, Some(b"first"), b"third"), Err(Refusal::Conflict));
    assert_eq!(put(&mut relay, &two, Some(b"first"), b"second"), Ok(()), "the first answer may be lost");
    assert_eq!(relay.people(&one).unwrap().unwrap(), b"second");
    assert_eq!(relay.inbox_with_people(&one, 0, NOW).unwrap().1.list, Some(Sha256::digest(b"second").into()));

    let most = vec![1; MAX_PEOPLE_BYTES + 1];
    assert_eq!(put(&mut relay, &one, Some(b"second"), &most), Err(Refusal::TooLarge));
    assert_eq!(put(&mut relay, &one, Some(b"second"), b""), Err(Refusal::Malformed));
    assert_eq!(relay.replace_people(&one, b"x"), Err(Refusal::Malformed));
    put(&mut relay, &one, Some(b"second"), &most[1..]).unwrap();

    // Another identity has another list, and a removed device has none.
    relay.invite(&[2; 16], NOW).unwrap();
    let stranger = register(&mut relay, &started(9), 9, [2; 16], 1).unwrap();
    assert_eq!(relay.people(&stranger), Ok(None));
    put(&mut relay, &stranger, None, b"a stranger's").unwrap();
    assert_eq!(relay.people(&two).unwrap().unwrap(), &most[1..]);
    relay.add_entries(log.id(), &entries(&revoke(&log, 2, Some(1)), log.entries().len())).unwrap();
    assert_eq!(relay.people(&two), Err(Refusal::Removed));
    assert_eq!(put(&mut relay, &two, Some(&most[1..]), b"x"), Err(Refusal::Removed));
}

/// How much an upload of this many encrypted bytes sets aside.
const fn room(payload: u64) -> u64 {
    payload + MIB
}

#[test]
fn one_person_uses_only_their_share() {
    let (mut relay, disk, log, [one, two, _]) = with_people(limits());
    let (ana, ben, drop) = (Side::from(&visitor(ANA)), Side::from(&visitor(BEN)), drop_id(ANA));
    let left = |relay: &Tested, side: &Side, drop| relay.drop_status(side, drop, 0).unwrap().room_left;
    let start = left(&relay, &ana, drop);
    // Even when the notes take all they can, one file of the largest size fits.
    for (side, n) in [&ana, &(&one).into()].into_iter().flat_map(|side| (0..32).map(move |n| (side, n))) {
        relay.leave_note(side, drop, slot(n), &vec![1; MAX_NOTE_BYTES], NOW).unwrap();
    }
    let most = encrypted_bytes(500 * MIB).unwrap();
    assert_eq!((left(&relay, &ana, drop), start), (most, most + 64 * MIB));
    let one_more = Upload::from_person(&log, 7, most + 1, ANA, &[2]);
    assert_eq!(one_more.arrive(&mut relay, 1, NOW), Err(Refusal::TooLarge));
    let large = Upload::from_person(&log, 7, most, ANA, &[2]);
    large.send_all(&mut relay, &disk);
    assert_eq!(left(&relay, &ana, drop), 0);
    assert_eq!(Upload::from_person(&log, 8, 1, ANA, &[2]).arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    // A note of the same size can still replace one.
    relay.leave_note(&ana, drop, slot(1), &vec![2; MAX_NOTE_BYTES], NOW).unwrap();

    // The share of all people: Ben gets what's left of it, to the byte.
    let rest = 1000 * MIB - room(most) - 64 * MIB;
    assert_eq!(left(&relay, &ben, drop_id(BEN)), rest - MIB);
    assert_eq!(Upload::from_person(&log, 9, rest - MIB + 1, BEN, &[2]).arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    Upload::from_person(&log, 9, rest - MIB, BEN, &[2]).send_all(&mut relay, &disk);
    assert_eq!(relay.leave_note(&ben, drop_id(BEN), slot(1), b"x", NOW), Err(Refusal::Full));

    // The other half is for own devices, whatever people do.
    for n in 20..22 {
        Upload::new(&log, n, 499 * MIB).send_all(&mut relay, &disk);
    }
    assert_eq!(relay.usage(&two).unwrap().used, 2000 * MIB);
    assert_eq!(Upload::new(&log, 22, 1).arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    let totals = relay.totals(NOW).unwrap();
    assert_eq!((totals.own.stored.0, totals.people.stored.0, totals.reserved_bytes), (2, 2, 2000 * MIB));

    // An end makes room.
    relay.answer(&two, large.id(), &large.receipt(Outcome::Delivered, 2), NOW).unwrap();
    relay.leave_note(&ben, drop_id(BEN), slot(1), b"x", NOW).unwrap();
    Upload::from_person(&log, 8, 400 * MIB, ANA, &[2]).send(&mut relay, &disk, 1, NOW).unwrap();
}

#[test]
fn own_devices_can_use_what_people_dont() {
    let (mut relay, disk, log, _) = with_people(limits());
    for n in 1..=4 {
        Upload::new(&log, n, if n < 4 { 499 * MIB } else { 399 * MIB }).send_all(&mut relay, &disk);
    }
    let ana = Side::from(&visitor(ANA));
    assert_eq!(relay.drop_status(&ana, drop_id(ANA), 0).unwrap().room_left, 99 * MIB);
    assert_eq!(Upload::from_person(&log, 9, 100 * MIB, ANA, &[2]).arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    assert!(Upload::from_person(&log, 9, 99 * MIB, ANA, &[2]).arrive(&mut relay, 1, NOW).is_ok());
}

#[test]
fn files_that_never_come_hold_nobody_up() {
    let (mut relay, disk, log, [one, ..]) = with_people(limits());
    make(&mut relay, &one, 102).unwrap();
    // Two people say that they'll send as much as people may.
    let promised = [(1, ANA), (2, BEN)].map(|(n, drop)| Upload::from_person(&log, n, 499 * MIB, drop, &[2]));
    for file in &promised {
        file.arrive(&mut relay, 1, NOW).unwrap();
    }
    let honest = Upload::from_person(&log, 3, MIB, 102, &[2]);
    assert_eq!(honest.arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    // Notes don't wait for that, from either side. Nor do own devices, even if the disk is small.
    relay.leave_note(&(&one).into(), drop_id(102), slot(1), &[7; 2048], NOW).unwrap();
    relay.leave_note(&(&visitor(102)).into(), drop_id(102), slot(1), &[7; 2048], NOW).unwrap();
    disk.0.borrow_mut().0 = 700 * MIB;
    let own = Upload::new(&log, 9, 400 * MIB);
    own.send(&mut relay, &disk, 1, NOW).unwrap();

    // Now the disk can't take what was promised. Whoever is refused leaves the room to others.
    for file in &promised {
        assert_eq!(file.arrive(&mut relay, 2, NOW), Err(Refusal::Full));
    }
    honest.send_all(&mut relay, &disk);
    disk.0.borrow_mut().0 = 10_000 * MIB;
    promised[0].send(&mut relay, &disk, 1, NOW).unwrap();

    // The one that never came is forgotten, and can still come.
    relay.clean_up(NOW + ROOM_SECONDS).unwrap();
    assert_eq!(relay.totals(NOW).unwrap().people.uploading, (1, 64 * MIB));
    assert_eq!(relay.status(&visitor(BEN), promised[1].id(), NOW), Err(Refusal::NotFound));
    for number in 0..=promised[1].preamble.parts() {
        promised[1].send(&mut relay, &disk, number, NOW + ROOM_SECONDS).unwrap();
    }
}

#[test]
fn the_owners_notes_dont_need_the_share_of_people() {
    let (mut relay, disk, log, [one, ..]) = with_people(limits());
    for (n, drop) in [(1, ANA), (2, BEN)] {
        Upload::from_person(&log, n, 499 * MIB, drop, &[2]).send_all(&mut relay, &disk);
    }
    assert_eq!(relay.leave_note(&(&visitor(ANA)).into(), drop_id(ANA), slot(1), b"x", NOW), Err(Refusal::Full));
    relay.leave_note(&(&one).into(), drop_id(ANA), slot(1), &[7; 2048], NOW).unwrap();
}

#[test]
fn one_person_has_only_so_many_files() {
    let (mut relay, disk, log, [_, two, _]) = with_people(limits());
    let file = |n, drop| Upload::from_person(&log, n, 1000, drop, &[2]);
    for n in 1..=5 {
        file(n, ANA).send(&mut relay, &disk, 1, NOW).unwrap();
    }
    assert_eq!(file(6, ANA).arrive(&mut relay, 1, NOW), Err(Refusal::TooMany));
    file(200, BEN).send(&mut relay, &disk, 1, NOW).unwrap();
    // Nor do they count for own devices, which also have 5 here.
    for n in 201..=205 {
        Upload::new(&log, n, 1000).send(&mut relay, &disk, 1, NOW).unwrap();
    }
    assert_eq!(Upload::new(&log, 206, 1000).arrive(&mut relay, 1, NOW), Err(Refusal::TooMany));

    for n in 1..=5 {
        file(n, ANA).send(&mut relay, &disk, 0, NOW).unwrap();
    }
    for n in 6..=50 {
        file(n, ANA).send_all(&mut relay, &disk);
    }
    assert_eq!(file(51, ANA).arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    let first = file(1, ANA);
    relay.answer(&two, first.id(), &first.receipt(Outcome::Declined, 2), NOW).unwrap();
    file(51, ANA).send_all(&mut relay, &disk);
}

#[test]
fn one_device_takes_a_file_and_the_others_leave_it_alone() {
    let (mut relay, disk, log, [_, two, three]) = with_people(limits());
    let send = |relay: &mut Tested, n| {
        let file = Upload::from_person(&log, n, MIB, ANA, &[2, 3]);
        file.send_all(relay, &disk);
        file
    };
    let settled = |relay: &Tested, now| relay.inbox_with_people(&three, 0, now).unwrap().1.settled;
    let failed = Outcome::Failed(Problem::NoSpace);

    let file = send(&mut relay, 7);
    relay.claim(&two, file.id(), false, NOW).unwrap();
    assert_eq!(settled(&relay, NOW), [Settled { transfer: file.id(), device: id(2), fate: Fate::Claimed }]);
    assert_eq!(relay.claim(&three, file.id(), false, NOW), Err(Refusal::Conflict));
    for outcome in [Outcome::Declined, failed] {
        assert_eq!(relay.answer(&three, file.id(), &file.receipt(outcome, 3), NOW), Err(Refusal::Conflict));
    }
    assert!(relay.payload(&two, file.id(), NOW).is_ok(), "the download goes on");
    // Its claim lapsed, so another can have it. The first one then can't decline either.
    let later = NOW + 600;
    assert_eq!(settled(&relay, later), []);
    relay.claim(&three, file.id(), false, later).unwrap();
    assert_eq!(relay.answer(&two, file.id(), &file.receipt(Outcome::Declined, 2), later), Err(Refusal::Conflict));
    assert_eq!(relay.answer(&three, file.id(), &file.receipt(Outcome::Delivered, 3), later), Ok(Some(Outcome::Delivered)));
    // Device 2 got it directly at the same time. The sender's answer stays the first one.
    assert_eq!(relay.answer(&two, file.id(), &file.receipt(Outcome::Delivered, 2), later), Ok(None));
    assert_eq!(relay.answer(&two, file.id(), &file.receipt(Outcome::Declined, 2), later), Err(Refusal::Conflict));
    assert_eq!(relay.status(&visitor(ANA), file.id(), later), Ok(RelayStatus::Answered(file.receipt(Outcome::Delivered, 3))));

    // Nobody has it, so one decline is enough for all. A device that has the file after all wins.
    let file = send(&mut relay, 8);
    assert_eq!(relay.answer(&two, file.id(), &file.receipt(Outcome::Declined, 2), NOW), Ok(Some(Outcome::Declined)));
    assert_eq!(relay.offer(&three, file.id(), NOW), Err(Refusal::Gone));
    assert_eq!(settled(&relay, NOW)[1], Settled { transfer: file.id(), device: id(2), fate: Fate::Declined });
    assert_eq!(relay.answer(&three, file.id(), &file.receipt(Outcome::Delivered, 3), NOW + 1), Ok(None));
    assert_eq!(relay.status(&visitor(ANA), file.id(), NOW + 1), Ok(RelayStatus::Answered(file.receipt(Outcome::Delivered, 3))));

    // The one that's getting it can change its mind.
    let file = send(&mut relay, 9);
    relay.claim(&two, file.id(), false, NOW).unwrap();
    assert_eq!(relay.answer(&two, file.id(), &file.receipt(Outcome::Declined, 2), NOW), Ok(Some(Outcome::Declined)));

    // Between own devices, everything is as it was.
    let own = Upload::with_keys(Upload::new(&log, 10, MIB).preamble, &[2, 3]);
    own.send_all(&mut relay, &disk);
    relay.claim(&two, own.id(), false, NOW).unwrap();
    assert_eq!(relay.answer(&three, own.id(), &own.receipt(Outcome::Declined, 3), NOW), Ok(Some(Outcome::Declined)));
    assert_eq!(relay.answer(&two, own.id(), &own.receipt(Outcome::Delivered, 2), NOW), Err(Refusal::Conflict));
}

#[test]
fn an_operator_can_turn_people_off() {
    let log = two_devices();
    let (mut relay, disk, one, _) = with_identity(&log, Limits { allows_people: false, ..limits() });
    assert_eq!(make(&mut relay, &one, ANA), Err(Refusal::Forbidden));
    Upload::new(&log, 7, MIB).send_all(&mut relay, &disk);
}
