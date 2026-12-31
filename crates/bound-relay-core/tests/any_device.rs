//! Files for any of the owner's devices: every one hears of them, and one takes each.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, dead_code)]

mod common;
use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use common::*;

/// Devices 1 to 4. The first sends, and the last may not use the relay.
fn with_four() -> (Tested, Disk, IdentityLog, [Session; 4]) {
    let all = Policy::UNRESTRICTED;
    let log = enroll(&enroll(&two_devices(), 3, all), 4, Policy { may_use_relay: false, ..all });
    let (relay, disk, one, _) = with_identity(&log, limits());
    (relay, disk, log, [1, 2, 3, 4].map(|n| Session { device: id(n), ..one }))
}
fn send(relay: &mut Tested, disk: &Disk, log: &IdentityLog, n: u8) -> Upload {
    let file = Upload::for_any(log, n, MIB, &[2, 3]);
    file.send_all(relay, disk);
    file
}
fn any(relay: &Tested, session: &Session, now: u64) -> AnyInbox {
    relay.inbox_with_any(session, 0, now).unwrap().2
}

#[test]
fn each_device_hears_of_it_and_older_ones_do_not() {
    let (mut relay, disk, log, [one, two, three, four]) = with_four();
    let own = Upload::new(&log, 1, MIB);
    own.send_all(&mut relay, &disk);
    let file = send(&mut relay, &disk, &log, 7);
    for session in [&two, &three] {
        assert_eq!(any(&relay, session, NOW), AnyInbox { waiting: vec![file.id()], settled: vec![] });
    }
    // Not the sender itself, nor one that may not use the relay.
    for session in [&one, &four] {
        assert_eq!(any(&relay, session, NOW), AnyInbox::default());
    }
    let (inbox, ..) = relay.inbox_with_any(&two, 0, NOW).unwrap();
    assert_eq!((inbox.waiting.as_slice(), inbox.newest), ([own.id()].as_slice(), 2), "others stay where they were");
    // To an older app it's as if there were no such file, whichever way it asks.
    let (with_people, _) = relay.inbox_with_people(&two, 0, NOW).unwrap();
    for inbox in [with_people, relay.inbox(&two, 0, NOW).unwrap()] {
        assert_eq!((inbox.waiting.as_slice(), inbox.newest), ([own.id()].as_slice(), 1));
    }
    assert_eq!((relay.may_ask(file.id(), false), relay.may_ask(file.id(), true)), (Err(Refusal::NotFound), Ok(())));
    assert_eq!(relay.may_ask(own.id(), false), Ok(()));
    // Also once something happened to it.
    relay.claim(&two, file.id(), false, NOW).unwrap();
    relay.answer(&two, file.id(), &file.receipt(Outcome::Delivered, 2), NOW).unwrap();
    assert_eq!(relay.inbox_with_people(&three, 0, NOW).unwrap().1.settled, []);
    assert_eq!(any(&relay, &three, NOW).settled, [Settled { transfer: file.id(), device: id(2), fate: Fate::Delivered }]);
}

#[test]
fn one_device_takes_it_and_the_others_leave_it_alone() {
    let (mut relay, disk, log, [one, two, three, _]) = with_four();
    let settled = |relay: &Tested, now| any(relay, &three, now).settled;
    let fate = |file: &Upload, by, fate| Settled { transfer: file.id(), device: id(by), fate };

    let file = send(&mut relay, &disk, &log, 7);
    relay.claim(&two, file.id(), false, NOW).unwrap();
    assert_eq!(settled(&relay, NOW), [fate(&file, 2, Fate::Claimed)]);
    assert_eq!(relay.claim(&three, file.id(), false, NOW), Err(Refusal::Conflict));
    for outcome in [Outcome::Declined, Outcome::Failed(Problem::NoSpace)] {
        assert_eq!(relay.answer(&three, file.id(), &file.receipt(outcome, 3), NOW), Err(Refusal::Conflict), "the one that gets it decides");
    }
    assert_eq!(relay.cancel(&one, file.id(), NOW), Err(Refusal::Conflict), "too late");
    // It stopped, so any of them can have it once the claim has lapsed.
    let later = NOW + 600;
    assert_eq!((settled(&relay, later - 1).len(), settled(&relay, later)), (1, vec![]));
    relay.claim(&three, file.id(), true, later).unwrap();
    assert_eq!(relay.claim(&two, file.id(), false, later + 600), Err(Refusal::Conflict), "a phone has longer");
    assert_eq!(relay.answer(&three, file.id(), &file.receipt(Outcome::Delivered, 3), later), Ok(Some(Outcome::Delivered)));
    assert_eq!(settled(&relay, later), [fate(&file, 3, Fate::Delivered)]);
    assert_eq!(relay.status(&one, file.id(), later), Ok(RelayStatus::Answered(file.receipt(Outcome::Delivered, 3))), "the sender hears who has it");
    assert_eq!(relay.status(&two, file.id(), later), Err(Refusal::NotFound), "it didn't send it");

    // One decline is enough for all, unless another has the file after all.
    let file = send(&mut relay, &disk, &log, 8);
    assert_eq!(relay.answer(&two, file.id(), &file.receipt(Outcome::Declined, 2), NOW), Ok(Some(Outcome::Declined)));
    assert_eq!((relay.offer(&three, file.id(), NOW), any(&relay, &three, NOW).waiting), (Err(Refusal::Gone), vec![]));
    assert!(settled(&relay, NOW).contains(&fate(&file, 2, Fate::Declined)));
    assert_eq!(relay.answer(&three, file.id(), &file.receipt(Outcome::Delivered, 3), NOW + 1), Ok(None));
    assert!(settled(&relay, NOW + 1).contains(&fate(&file, 3, Fate::Delivered)));
    assert_eq!(relay.answer(&two, file.id(), &file.receipt(Outcome::Declined, 2), NOW + 2), Err(Refusal::Conflict));

    let over = relay.inbox(&one, 0, NOW).unwrap().over;
    let file = send(&mut relay, &disk, &log, 9);
    assert_eq!(relay.cancel(&one, file.id(), NOW), Ok(true));
    assert_eq!((relay.offer(&two, file.id(), NOW), relay.claim(&three, file.id(), false, NOW)), (Err(Refusal::Gone), Err(Refusal::Gone)));
    assert_eq!((over, relay.inbox(&one, 0, NOW).unwrap().over), (2, 3), "the sender learns that something ended");
}

#[test]
fn a_removed_device_is_left_out_and_the_others_get_it() {
    let (mut relay, disk, log, [_, two, three, _]) = with_four();
    let before = send(&mut relay, &disk, &log, 6);
    relay.claim(&two, before.id(), false, NOW).unwrap();
    let removed = revoke(&log, 2, Some(1));
    relay.add_entries(log.id(), &entries(&removed, log.entries().len())).unwrap();
    // The sender hasn't heard yet, and device 4 may not use the relay.
    let file = Upload::for_any(&log, 7, MIB, &[2, 3, 4, 9]);
    file.send_all(&mut relay, &disk);
    assert_eq!(any(&relay, &three, NOW).waiting, [before.id(), file.id()]);
    assert_eq!(relay.claim(&two, file.id(), false, NOW), Err(Refusal::Removed));
    assert_eq!(relay.payload(&two, before.id(), NOW), Err(Refusal::Removed), "nor what it had claimed");
    let none = Upload::for_any(&log, 8, MIB, &[2, 4]);
    assert_eq!(none.send(&mut relay, &disk, 0, NOW), Err(Refusal::Forbidden));
    let own = Upload::with_keys(Upload::new(&log, 9, MIB).preamble, &[2, 3]);
    assert_eq!(own.send(&mut relay, &disk, 0, NOW), Err(Refusal::Forbidden), "a file for one device is refused as before");
}

#[test]
fn part_0_says_the_same_as_the_header() {
    let (mut relay, _, log, _) = with_four();
    let file = Upload::for_any(&log, 7, MIB, &[2, 3]);
    let as_own = Upload::with_keys(Upload::new(&log, 7, MIB).preamble, &[2, 3]);
    let as_persons = Upload::from_person(&log, 7, MIB, 100, &[2, 3]);
    let Ok(Arrival::Read(ticket)) = file.arrive(&mut relay, 0, NOW) else { panic!() };
    for other in [&as_own, &as_persons] {
        assert_eq!(relay.part_saved(&ticket, Some(&other.offer), NOW), Err(Refusal::Malformed));
    }
    assert_eq!(as_own.arrive(&mut relay, 1, NOW), Err(Refusal::Conflict), "the same transfer in another version");
    let stranger = Upload::header(&file.part(1), 2);
    assert_eq!(relay.part_arrives(file.id(), 1, &stranger, NOW), Err(Refusal::Unauthorized), "signed by another device");
    assert_eq!(relay.part_saved(&ticket, Some(&file.offer), NOW), Ok(Saved::Partly));
}

#[test]
fn only_phones_that_know_such_files_are_told() {
    let (mut relay, disk, log, [_, two, three, _]) = with_four();
    relay.turn_on_push();
    let save = |relay: &mut Tested, session: &Session, knows_any| {
        relay.save_push_token(session, session.device, &encode_push_token(&session.device.0), knows_any, NOW).unwrap();
    };
    // Which phones Apple is asked to tell.
    let told = |relay: &mut Tested| {
        let mut tokens = vec![];
        while let NextPush::Send(push) = relay.next_push(NOW).unwrap() {
            relay.pushed(&push, PushAnswer::Sent, NOW).unwrap();
            tokens.push(push.token);
        }
        tokens
    };
    save(&mut relay, &two, false);
    save(&mut relay, &three, true);
    send(&mut relay, &disk, &log, 7);
    assert_eq!(told(&mut relay), [id(3).0]);
    Upload::new(&log, 8, MIB).send_all(&mut relay, &disk);
    assert_eq!(told(&mut relay), [id(2).0], "about other files it hears as before");
    // An app that was updated says so when it saves its token again.
    save(&mut relay, &two, true);
    send(&mut relay, &disk, &log, 9);
    assert_eq!(told(&mut relay).len(), 2);
    // And the other way round, also when the push was waiting already.
    send(&mut relay, &disk, &log, 10);
    save(&mut relay, &two, false);
    assert_eq!(told(&mut relay), [id(3).0]);
}

#[test]
fn they_take_the_same_room_as_others() {
    let (mut relay, disk, log, [_, two, ..]) = with_four();
    for n in 1..=4 {
        Upload::for_any(&log, n, 499 * MIB, &[2, 3]).send_all(&mut relay, &disk);
    }
    assert_eq!(relay.usage(&two).unwrap().used, 2000 * MIB, "counted once, and not for each device");
    assert_eq!(Upload::for_any(&log, 5, MIB, &[2]).arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    assert_eq!(relay.totals(NOW).unwrap().own.stored.0, 4);
}
