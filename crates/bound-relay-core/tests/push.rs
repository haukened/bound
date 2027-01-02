//! When a relay tells Apple about a file, and when it doesn't.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, dead_code)]

mod common;
use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use common::*;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// A relay that sends pushes, and that has a token of device 2.
fn with_token() -> (Tested, Disk, Session, Session) {
    let (mut relay, disk, one, two) = with_identity(&two_devices(), limits());
    relay.turn_on_push(Service::Apple);
    save(&mut relay, &two, b"token", NOW);
    (relay, disk, one, two)
}
fn save(relay: &mut Tested, session: &Session, token: &[u8], now: u64) {
    relay.save_push_token(session, session.device, Service::Apple, &encode_push_token(token), now).unwrap();
}
fn send(relay: &mut Tested, disk: &Disk, n: u8, now: u64) -> TransferId {
    let mut preamble = Upload::new(&two_devices(), n, MIB).preamble;
    preamble.expires_at = now + 7 * DAY;
    let upload = Upload::with(preamble, 2);
    upload.send(relay, disk, 0, now).unwrap();
    upload.send(relay, disk, 1, now).unwrap();
    upload.id()
}
#[track_caller]
fn next(relay: &mut Tested, now: u64) -> PushToSend {
    match relay.next_push(Service::Apple, now).unwrap() {
        NextPush::Send(push) => push,
        NextPush::Wait(until) => panic!("waits until {}", until - NOW),
        NextPush::Nothing => panic!("nothing"),
    }
}
fn waits(relay: &mut Tested, now: u64) -> Option<u64> {
    match relay.next_push(Service::Apple, now).unwrap() {
        NextPush::Send(_) => panic!("there's one now"),
        NextPush::Wait(until) => Some(until),
        NextPush::Nothing => None,
    }
}

#[test]
fn a_complete_file_causes_one_push() {
    let (mut relay, disk, ..) = with_token();
    let upload = Upload::new(&two_devices(), 7, 130 * MIB);
    for number in [1, 0, 3] {
        upload.send(&mut relay, &disk, number, NOW).unwrap();
        assert_eq!(waits(&mut relay, NOW), None, "it isn't complete");
    }
    let Arrival::Read(last) = upload.arrive(&mut relay, 2, NOW).unwrap() else { panic!() };
    assert_eq!(upload.send(&mut relay, &disk, 2, NOW), Ok(Saved::Stored));
    let push = next(&mut relay, NOW);
    assert_eq!((push.transfer, push.token.as_slice(), push.expires_at), (upload.id(), b"token".as_slice(), NOW + 7 * DAY));
    relay.pushed(&push, PushAnswer::Sent, NOW).unwrap();
    assert_eq!(relay.part_saved(&last, None, NOW), Ok(Saved::Stored), "the last part arrived twice");
    relay.clean_up(NOW + 2 * HOUR).unwrap();
    assert_eq!(waits(&mut relay, NOW + 2 * HOUR), None);
}

#[test]
fn only_a_device_itself_saves_or_deletes_its_token() {
    let (mut relay, disk, one, two) = with_token();
    let body = encode_push_token(b"other");
    assert_eq!(relay.save_push_token(&one, two.device, Service::Apple, &body, NOW), Err(Refusal::Forbidden), "another device of the owner");
    assert_eq!(relay.remove_push_token(&one, two.device, Service::Apple), Err(Refusal::Forbidden));

    let stranger = Session { identity: enroll_other().id(), device: id(3) };
    assert_eq!(relay.save_push_token(&stranger, id(3), Service::Apple, &body, NOW), Err(Refusal::Unauthorized), "unknown here");
    // Another owner who says that they have the same device.
    relay.invite(&[2; 16], NOW).unwrap();
    let other = enroll_other();
    let three = register(&mut relay, &other, 3, [2; 16], 9).unwrap();
    assert_eq!(relay.save_push_token(&three, two.device, Service::Apple, &body, NOW), Err(Refusal::Forbidden));
    assert_eq!(relay.remove_push_token(&three, two.device, Service::Apple), Err(Refusal::Forbidden));
    let two_there = Session { device: two.device, ..three };
    save(&mut relay, &two_there, b"theirs", NOW);
    relay.remove_push_token(&two_there, two.device, Service::Apple).unwrap();

    for bad in [&b""[..], b"token", &encode_push_token(b""), &encode_push_token(&[1; 201]), &[&body[..], b"x"].concat()] {
        assert_eq!(relay.save_push_token(&two, two.device, Service::Apple, bad, NOW), Err(Refusal::Malformed));
    }
    send(&mut relay, &disk, 7, NOW);
    assert_eq!(next(&mut relay, NOW).token, b"token", "nothing of that changed it");
    relay.remove_push_token(&two, two.device, Service::Apple).unwrap();
    assert_eq!(waits(&mut relay, NOW), None);
}

/// An identity of device 3, which also has device 2.
fn enroll_other() -> IdentityLog {
    let log = started(3);
    and(&log, Change::Enroll { device: device(2), policy: Policy::UNRESTRICTED }, &[Some(3), Some(2)])
}

#[test]
fn a_removed_device_loses_its_token() {
    let (mut relay, disk, _, two) = with_token();
    send(&mut relay, &disk, 7, NOW);
    let longer = revoke(&two_devices(), 2, Some(1));
    relay.add_entries(two.identity, &entries(&longer, 2)).unwrap();
    assert_eq!(relay.save_push_token(&two, two.device, Service::Apple, &encode_push_token(b"new"), NOW), Err(Refusal::Removed));
    assert_eq!(relay.remove_push_token(&two, two.device, Service::Apple), Err(Refusal::Removed));
    assert!(relay.store().push_token(two.identity, two.device).unwrap().is_none());
    assert_eq!(waits(&mut relay, NOW), None);
}

#[test]
fn a_device_that_may_not_receive_gets_no_push() {
    let (mut relay, disk, _, two) = with_token();
    send(&mut relay, &disk, 7, NOW);
    let policy = Policy { may_receive: false, ..Policy::UNRESTRICTED };
    let longer = and(&two_devices(), Change::SetPolicy { device: id(2), policy }, &[Some(1)]);
    relay.add_entries(two.identity, &entries(&longer, 2)).unwrap();
    assert_eq!(waits(&mut relay, NOW), None);
}

#[test]
fn a_device_that_reads_about_it_gets_no_push() {
    let (mut relay, disk, _, two) = with_token();
    let first = send(&mut relay, &disk, 7, NOW);
    relay.offer(&two, first, NOW).unwrap();
    assert_eq!(waits(&mut relay, NOW), None, "it was faster");

    // Two requests, as when the network changes.
    relay.listens(&two);
    relay.listens(&two);
    relay.stops_listening(&two);
    let second = send(&mut relay, &disk, 8, NOW);
    assert_eq!(waits(&mut relay, NOW), Some(NOW + 10));
    assert_eq!(waits(&mut relay, NOW + 9), Some(NOW + 10));
    assert_eq!(next(&mut relay, NOW + 10).transfer, second, "it had its time");
    relay.offer(&two, second, NOW + 10).unwrap();
    assert_eq!(waits(&mut relay, NOW + 10), None);
    relay.stops_listening(&two);

    // It reads while Apple answers.
    let third = send(&mut relay, &disk, 9, NOW);
    let push = next(&mut relay, NOW);
    relay.offer(&two, third, NOW).unwrap();
    relay.pushed(&push, PushAnswer::NotNow(0), NOW).unwrap();
    assert_eq!(waits(&mut relay, NOW + HOUR), None);
}

#[test]
fn failures_are_tried_again_until_the_file_ends() {
    let (mut relay, disk, ..) = with_token();
    let id = send(&mut relay, &disk, 7, NOW);
    let mut now = NOW;
    let mut pauses = vec![];
    for _ in 0..9 {
        let push = next(&mut relay, now);
        relay.pushed(&push, PushAnswer::NotNow(0), now).unwrap();
        let until = waits(&mut relay, now).unwrap();
        pauses.push(until - now);
        now = until;
    }
    assert_eq!(pauses, [30, 60, 120, 240, 480, 960, 1920, 3600, 3600]);
    // A new file doesn't make it ask Apple sooner.
    let push = next(&mut relay, now);
    relay.pushed(&push, PushAnswer::NotNow(900), now).unwrap();
    send(&mut relay, &disk, 8, now);
    assert_eq!(waits(&mut relay, now), Some(now + 3600));
    // Once it works, everything goes on at once.
    now += 3600;
    let push = next(&mut relay, now);
    relay.pushed(&push, PushAnswer::Sent, now).unwrap();
    let second = next(&mut relay, now);
    assert_ne!(second.transfer, push.transfer);
    assert!([push.transfer, second.transfer].contains(&id));
    relay.pushed(&second, PushAnswer::NotNow(0), now).unwrap();
    assert_eq!(waits(&mut relay, now + 8 * DAY), None, "the files ended");
}

#[test]
fn one_busy_device_doesnt_hold_up_others() {
    let (mut relay, disk, one, _) = with_token();
    save(&mut relay, &one, b"one", NOW);
    send(&mut relay, &disk, 7, NOW);
    let push = next(&mut relay, NOW);
    relay.pushed(&push, PushAnswer::TooMany(0), NOW).unwrap();
    assert_eq!(waits(&mut relay, NOW), Some(NOW + 30));
    let mut preamble = Upload::to(&two_devices(), 8, MIB, 1).preamble;
    preamble.sender = id(1).into();
    let upload = Upload::with(preamble, 1);
    upload.send(&mut relay, &disk, 0, NOW).unwrap();
    upload.send(&mut relay, &disk, 1, NOW).unwrap();
    assert_eq!(next(&mut relay, NOW).token, b"one");
}

#[test]
fn trouble_with_one_service_doesnt_hold_up_the_other() {
    let (mut relay, disk, one, _) = with_token();
    relay.turn_on_push(Service::Google);
    relay.save_push_token(&one, one.device, Service::Google, &encode_push_token(b"phone"), NOW).unwrap();
    send(&mut relay, &disk, 7, NOW);
    let push = next(&mut relay, NOW);
    relay.pushed(&push, PushAnswer::NotNow(900), NOW).unwrap();
    let mut preamble = Upload::to(&two_devices(), 8, MIB, 1).preamble;
    preamble.sender = id(1).into();
    Upload::with(preamble, 1).send_all(&mut relay, &disk);
    assert_eq!(waits(&mut relay, NOW), Some(NOW + 900));
    let NextPush::Send(push) = relay.next_push(Service::Google, NOW).unwrap() else { panic!() };
    assert_eq!(push.token, b"phone");
    // Google asks for more time than the relay would take.
    relay.pushed(&push, PushAnswer::TooMany(60), NOW).unwrap();
    assert!(matches!(relay.next_push(Service::Google, NOW).unwrap(), NextPush::Wait(until) if until == NOW + 60));

    // The phone goes to the other service. What waited for the first one is dropped.
    save(&mut relay, &one, b"apples", NOW);
    assert!(matches!(relay.next_push(Service::Google, NOW + 60).unwrap(), NextPush::Nothing));
}

#[test]
fn a_token_that_apple_refuses_is_deleted() {
    let (mut relay, disk, _, two) = with_token();
    let has_token = |relay: &Tested| relay.store().push_token(two.identity, two.device).unwrap().is_some();
    let refuse = |relay: &mut Tested, n, answer| {
        send(relay, &disk, n, NOW);
        let push = next(relay, NOW);
        if n == 9 {
            save(relay, &two, b"new", NOW);
        }
        relay.pushed(&push, answer, NOW).unwrap();
        assert_eq!(waits(relay, NOW + DAY), None, "it isn't tried again");
        has_token(relay)
    };
    assert!(refuse(&mut relay, 7, PushAnswer::Refused), "it's about the push");
    assert!(refuse(&mut relay, 8, PushAnswer::BadToken(Some(NOW - 1))), "the app sent it again since");
    assert!(refuse(&mut relay, 9, PushAnswer::BadToken(None)), "there's a newer one");
    assert!(!refuse(&mut relay, 10, PushAnswer::BadToken(Some(NOW))));
    save(&mut relay, &two, b"token", NOW);
    assert!(!refuse(&mut relay, 11, PushAnswer::BadToken(None)));
}

#[test]
fn a_token_lapses_after_90_days() {
    let (mut relay, disk, _, two) = with_token();
    relay.clean_up(NOW + 90 * DAY).unwrap();
    assert!(relay.store().push_token(two.identity, two.device).unwrap().is_some());
    send(&mut relay, &disk, 7, NOW + 90 * DAY);
    assert_eq!(waits(&mut relay, NOW + 90 * DAY), None);
    relay.clean_up(NOW + 90 * DAY + 1).unwrap();
    assert!(relay.store().push_token(two.identity, two.device).unwrap().is_none());
}

#[test]
fn a_device_gets_at_most_60_in_an_hour() {
    let (mut relay, disk, _, two) = with_token();
    for n in 0..70 {
        let id = send(&mut relay, &disk, n, NOW);
        match relay.next_push(Service::Apple, NOW).unwrap() {
            NextPush::Send(push) if n < 60 => relay.pushed(&push, PushAnswer::Sent, NOW).unwrap(),
            NextPush::Nothing if n >= 60 => {}
            _ => panic!("{n}"),
        }
        // Reading them doesn't reset the count.
        relay.offer(&two, id, NOW).unwrap();
        relay.answer(&two, id, &receipt(n), NOW).unwrap();
    }
    assert_eq!(waits(&mut relay, NOW + HOUR), None, "those go without");
    relay.clean_up(NOW + HOUR + 1).unwrap();
    send(&mut relay, &disk, 71, NOW + HOUR + 1);
    next(&mut relay, NOW + HOUR + 1);
}
#[test]
fn one_person_causes_pushes_for_10_files_in_an_hour() {
    let log = enroll(&two_devices(), 3, Policy::UNRESTRICTED);
    let (mut relay, disk, one, two) = with_identity(&log, limits());
    relay.turn_on_push(Service::Apple);
    save(&mut relay, &two, b"two", NOW);
    save(&mut relay, &Session { device: id(3), ..one }, b"three", NOW);
    for drop in [100, 101] {
        relay.make_drop(&one, drop_id(drop), &encode_new_drop(&public(drop))).unwrap();
    }
    // Returns how many phones are told.
    let mut told = |n, drop, now| {
        let mut preamble = Upload::from_person(&log, n, 1000, drop, &[2]).preamble;
        preamble.expires_at = now + DAY;
        let file = Upload::with_keys(preamble, &[2, 3]);
        for number in [0, 1] {
            file.send(&mut relay, &disk, number, now).unwrap();
        }
        let mut tokens = vec![];
        while let NextPush::Send(push) = relay.next_push(Service::Apple, now).unwrap() {
            assert_eq!(push.transfer, file.id());
            relay.pushed(&push, PushAnswer::Sent, now).unwrap();
            tokens.push(push.token);
        }
        // It counts even if the person takes it back.
        assert_eq!(relay.cancel(&Visitor { drop: drop_id(drop) }, file.id(), now), Ok(true));
        tokens.len()
    };
    for n in 1..=10 {
        assert_eq!(told(n, 100, NOW), 2, "one for each phone");
    }
    assert_eq!(told(11, 100, NOW), 0);
    assert_eq!(told(12, 101, NOW), 2, "somebody else");
    assert_eq!(told(13, 100, NOW + HOUR - 1), 0);
    assert_eq!(told(14, 100, NOW + HOUR), 2);
}

fn receipt(n: u8) -> Vec<u8> {
    let mut preamble = Upload::new(&two_devices(), n, MIB).preamble;
    preamble.expires_at = NOW + 7 * DAY;
    Upload::with(preamble, 2).receipt(Outcome::Declined, 2)
}

#[test]
fn without_push_nothing_is_kept_or_sent() {
    let (mut relay, disk, _, two) = with_identity(&two_devices(), limits());
    assert_eq!(relay.save_push_token(&two, two.device, Service::Apple, &encode_push_token(b"token"), NOW), Err(Refusal::NotFound));
    assert_eq!(relay.remove_push_token(&two, two.device, Service::Apple), Err(Refusal::NotFound));
    send(&mut relay, &disk, 7, NOW);
    assert_eq!(waits(&mut relay, NOW), None);
    relay.turn_on_push(Service::Apple);
    assert_eq!(waits(&mut relay, NOW), None, "it had no token when the file came");
}
