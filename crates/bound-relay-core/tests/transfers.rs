//! Encrypted files on their way through the relay.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, dead_code)]

mod common;
use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use common::*;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

#[test]
fn a_file_goes_through_in_any_order() {
    let log = two_devices();
    let (mut relay, disk, one, two) = with_identity(&log, limits());
    let upload = Upload::new(&log, 7, 130 * MIB);
    assert_eq!(relay.status(&one, upload.id(), NOW), Err(Refusal::NotFound));
    assert_eq!(upload.send(&mut relay, &disk, 3, NOW), Ok(Saved::Partly));
    assert_eq!(upload.send(&mut relay, &disk, 0, NOW), Ok(Saved::Partly));
    assert_eq!(upload.arrive(&mut relay, 3, NOW), Ok(Arrival::Known));
    assert_eq!(relay.status(&one, upload.id(), NOW), Ok(RelayStatus::Uploading(vec![1, 2])));
    assert_eq!(upload.send(&mut relay, &disk, 1, NOW), Ok(Saved::Partly));

    // Nobody sees it until it's complete.
    assert!(relay.inbox(&two, 0, NOW).unwrap().0.waiting.is_empty());
    assert_eq!(relay.claim(&two, upload.id(), false, NOW), Err(Refusal::NotFound));
    assert_eq!(upload.send(&mut relay, &disk, 2, NOW), Ok(Saved::Stored));
    assert_eq!(relay.status(&one, upload.id(), NOW), Ok(RelayStatus::Stored));

    let (inbox, ..) = relay.inbox(&two, 0, NOW).unwrap();
    assert_eq!((inbox.waiting, inbox.newest), (vec![upload.id()], 1));
    assert!(relay.inbox(&one, 0, NOW).unwrap().0.waiting.is_empty(), "it's only for device 2");
    assert_eq!(relay.offer(&two, upload.id(), NOW).unwrap().hash, upload.part(0).hash);
    assert_eq!(relay.offer(&one, upload.id(), NOW), Err(Refusal::NotFound));

    assert_eq!(relay.payload(&two, upload.id(), NOW), Err(Refusal::Conflict), "not claimed");
    assert_eq!(relay.claim(&two, upload.id(), false, NOW), Ok(NOW + 600));
    assert_eq!(relay.status(&one, upload.id(), NOW), Ok(RelayStatus::Claimed));
    assert_eq!(relay.payload(&two, upload.id(), NOW).unwrap().iter().map(|p| p.bytes / MIB).collect::<Vec<_>>(), [64, 64, 2]);
    assert_eq!(relay.payload(&two, upload.id(), NOW + 600), Err(Refusal::Conflict), "lapsed");
    assert_eq!(relay.cancel(&one, upload.id(), NOW), Err(Refusal::Conflict), "too late");

    let receipt = upload.receipt(Outcome::Delivered, 2);
    assert_eq!(relay.answer(&two, upload.id(), &receipt, NOW), Ok(Some(Outcome::Delivered)));
    assert_eq!(relay.answer(&two, upload.id(), &receipt, NOW), Ok(None), "sent again");
    assert_eq!(relay.status(&one, upload.id(), NOW), Ok(RelayStatus::Answered(receipt)));
    assert!(disk.0.borrow().1.is_empty(), "the file is gone");
    assert_eq!(upload.arrive(&mut relay, 1, NOW), Err(Refusal::Gone));
    assert_eq!(relay.answer(&two, upload.id(), &upload.receipt(Outcome::Declined, 2), NOW), Err(Refusal::Conflict));
}

#[test]
fn only_the_sender_uploads_and_only_what_it_signed() {
    let log = two_devices();
    let (mut relay, disk, ..) = with_identity(&log, limits());
    let upload = Upload::new(&log, 7, 130 * MIB);
    let part = upload.part(1);
    let mut try_part = |id, number, header: &[u8]| relay.part_arrives(id, number, header, NOW);
    assert_eq!(try_part(upload.id(), 1, &Upload::header(&part, 2)), Err(Refusal::Unauthorized), "signed by another");
    assert_eq!(try_part(upload.id(), 2, &Upload::header(&part, 1)), Err(Refusal::Malformed), "another number");
    assert_eq!(try_part(TransferId([8; 16]), 1, &Upload::header(&part, 1)), Err(Refusal::Malformed));
    let mut changed = Upload::header(&part, 1);
    let last = changed.len() - 1;
    changed[last] ^= 1;
    assert_eq!(try_part(upload.id(), 1, &changed), Err(Refusal::Unauthorized));

    upload.send(&mut relay, &disk, 1, NOW).unwrap();
    let other = UploadPart { hash: [99; 32], ..part };
    assert_eq!(relay.part_arrives(upload.id(), 1, &Upload::header(&other, 1), NOW), Err(Refusal::Conflict));
    let other = Upload::new(&log, 7, 131 * MIB);
    assert_eq!(other.arrive(&mut relay, 1, NOW), Err(Refusal::Conflict), "the same ID for something else");

    // Part 0 has to be about the same transfer.
    let Ok(Arrival::Read(ticket)) = upload.arrive(&mut relay, 0, NOW) else { panic!() };
    assert_eq!(relay.part_saved(&ticket, Some(&other.offer), NOW), Err(Refusal::Malformed));
    assert_eq!(relay.part_saved(&ticket, None, NOW), Err(Refusal::Malformed));
}

#[test]
fn policy_counts_at_both_ends() {
    let restricted = |policy| enroll(&enroll(&started(1), 2, policy), 3, Policy::UNRESTRICTED);
    let all = Policy::UNRESTRICTED;
    for policy in [Policy { may_receive: false, ..all }, Policy { may_use_relay: false, ..all }] {
        let log = restricted(policy);
        let (mut relay, disk, ..) = with_identity(&log, limits());
        assert_eq!(Upload::new(&log, 7, 1).send(&mut relay, &disk, 0, NOW), Err(Refusal::Forbidden));
    }
    for policy in [Policy { may_send: false, ..all }, Policy { may_use_relay: false, ..all }] {
        let log = restricted(policy);
        let (mut relay, ..) = with_identity(&log, limits());
        let mut upload = Upload::to(&log, 7, 1, 3);
        upload.preamble.sender = id(2).into();
        let refused = relay.part_arrives(upload.id(), 0, &Upload::header(&upload.part(0), 2), NOW);
        assert_eq!(refused, Err(Refusal::Forbidden));
    }

    // The policy changes while the file waits.
    let log = two_devices();
    let (mut relay, disk, _, two) = with_identity(&log, limits());
    let upload = Upload::new(&log, 7, 1);
    upload.send_all(&mut relay, &disk);
    let change = Change::SetPolicy { device: id(2), policy: Policy { may_use_relay: false, ..all } };
    relay.add_entries(log.id(), &entries(&and(&log, change, &[Some(1)]), 2)).unwrap();
    assert!(relay.inbox(&two, 0, NOW).unwrap().0.waiting.is_empty());
    assert_eq!(relay.claim(&two, upload.id(), false, NOW), Err(Refusal::Forbidden));

    // The sender is removed during an upload.
    let log = two_devices();
    let (mut relay, ..) = with_identity(&log, limits());
    let Ok(Arrival::Read(ticket)) = upload.arrive(&mut relay, 1, NOW) else { panic!() };
    relay.add_entries(log.id(), &entries(&revoke(&log, 1, Some(2)), 2)).unwrap();
    assert_eq!(relay.part_saved(&ticket, None, NOW), Err(Refusal::Removed));
    assert_eq!(upload.arrive(&mut relay, 0, NOW), Err(Refusal::Removed));
}

#[test]
fn nothing_goes_over_the_limits() {
    let log = two_devices();
    let refusal = |change: fn(&mut Limits), sizes: &[u64]| {
        let mut limits = limits();
        change(&mut limits);
        let (mut relay, ..) = with_identity(&log, limits);
        let results: Vec<_> =
            sizes.iter().enumerate().map(|(n, size)| Upload::new(&log, n as u8, size * MIB).arrive(&mut relay, 1, NOW).err()).collect();
        assert!(results[..results.len() - 1].iter().all(Option::is_none), "{results:?}");
        results.last().copied().flatten()
    };
    assert_eq!(refusal(|_| {}, &[500]), None);
    assert_eq!(refusal(|_| {}, &[501]), Some(Refusal::TooLarge));
    // What's declared counts from the first part on, so uploads at the same time can't add up to more.
    assert_eq!(refusal(|l| l.identity_bytes = 300 * MIB, &[149, 149]), None);
    assert_eq!(refusal(|l| l.identity_bytes = 300 * MIB, &[149, 150]), Some(Refusal::Full));
    assert_eq!(refusal(|l| l.total_bytes = Some(300 * MIB), &[149, 150]), Some(Refusal::Full));
    assert_eq!(refusal(|l| l.free_bytes = 9700 * MIB, &[149, 149]), None);
    assert_eq!(refusal(|l| l.free_bytes = 9700 * MIB, &[149, 150]), Some(Refusal::Full));
    assert_eq!(refusal(|_| {}, &[1; 6]), Some(Refusal::TooMany));

    let (mut relay, ..) = with_identity(&log, limits());
    let mut upload = Upload::new(&log, 7, MIB);
    upload.preamble.part_bytes = 1024.try_into().unwrap();
    assert_eq!(relay.part_arrives(upload.id(), 0, &Upload::header(&upload.part(0), 1), NOW), Err(Refusal::Malformed), "tiny parts");
    let huge = Upload::new(&log, 8, u64::MAX);
    assert_eq!(huge.arrive(&mut relay, 0, NOW), Err(Refusal::TooLarge));
}

#[test]
fn space_is_free_again_after_the_end() {
    let log = two_devices();
    let (mut relay, disk, one, two) = with_identity(&log, Limits { identity_bytes: 100 * MIB, ..limits() });
    let first = Upload::new(&log, 1, 90 * MIB);
    first.send_all(&mut relay, &disk);
    let second = Upload::new(&log, 2, 90 * MIB);
    assert_eq!(second.arrive(&mut relay, 1, NOW), Err(Refusal::Full));
    relay.answer(&two, first.id(), &first.receipt(Outcome::Failed(Problem::NoSpace), 2), NOW).unwrap();
    second.send(&mut relay, &disk, 1, NOW).unwrap();
    assert_eq!(relay.cancel(&two, second.id(), NOW), Err(Refusal::NotFound), "only the sender can");
    assert_eq!(relay.cancel(&one, second.id(), NOW), Ok(true));
    assert_eq!(relay.cancel(&one, second.id(), NOW), Ok(false), "sent again");
    assert_eq!(relay.status(&one, second.id(), NOW), Ok(RelayStatus::Cancelled));
    assert_eq!(second.arrive(&mut relay, 2, NOW), Err(Refusal::Gone));
    assert_eq!(relay.totals(NOW), Ok(Totals::default()));
    assert!(disk.0.borrow().1.is_empty());
}

#[test]
fn time_runs_out() {
    let log = two_devices();
    let (mut relay, disk, one, two) = with_identity(&log, Limits { lifetime: DAY, ..limits() });
    let [slow, waiting, late] = [1, 2, 3].map(|n| Upload::new(&log, n, MIB));
    slow.send(&mut relay, &disk, 1, NOW).unwrap();
    waiting.send_all(&mut relay, &disk);
    late.send_all(&mut relay, &disk);
    let end = NOW + DAY;
    relay.claim(&two, late.id(), false, end - 1).unwrap();
    assert_eq!(relay.clean_up(end - 1), Ok(0));

    // Even before anything is cleaned up.
    assert_eq!(relay.inbox(&two, 0, end).unwrap().0.waiting, [late.id()]);
    assert_eq!(relay.claim(&two, waiting.id(), false, end), Err(Refusal::Gone));
    assert_eq!(relay.offer(&two, waiting.id(), end), Err(Refusal::Gone));
    assert_eq!(relay.status(&one, waiting.id(), end), Ok(RelayStatus::Expired));
    assert_eq!(slow.arrive(&mut relay, 0, end), Err(Refusal::Gone));

    // What's being fetched may finish, but not get more time.
    assert_eq!(relay.clean_up(end), Ok(2));
    assert_eq!(disk.0.borrow().1, [late.id(); 2]);
    assert!(relay.payload(&two, late.id(), end + 598).is_ok());
    assert_eq!(relay.claim(&two, late.id(), false, end + 1), Err(Refusal::Gone));
    assert_eq!(relay.payload(&two, late.id(), end + 599), Err(Refusal::Gone));
    assert_eq!(relay.clean_up(end + 599), Ok(1));
    assert!(disk.0.borrow().1.is_empty());

    // A receipt proves that it was saved in time.
    assert_eq!(relay.answer(&two, late.id(), &late.receipt(Outcome::Declined, 2), end + 700), Err(Refusal::Gone));
    let receipt = late.receipt(Outcome::Delivered, 2);
    relay.answer(&two, late.id(), &receipt, end + 700).unwrap();
    assert_eq!(relay.status(&one, late.id(), end + 700), Ok(RelayStatus::Answered(receipt)));

    // The outcome is remembered for a while.
    relay.clean_up(end + 30 * DAY).unwrap();
    assert!(relay.status(&one, waiting.id(), end).is_ok());
    relay.clean_up(end + 31 * DAY).unwrap();
    assert_eq!(relay.status(&one, waiting.id(), end), Err(Refusal::NotFound));
}

#[test]
fn an_upload_that_never_comes_is_forgotten() {
    let log = two_devices();
    let (mut relay, disk, one, _) = with_identity(&log, Limits { identity_bytes: 100 * MIB, ..limits() });
    let [first, second] = [1, 2].map(|n| Upload::new(&log, n, 90 * MIB));
    first.arrive(&mut relay, 1, NOW).unwrap();
    relay.clean_up(NOW + ROOM_SECONDS - 1).unwrap();
    assert_eq!(second.arrive(&mut relay, 1, NOW + ROOM_SECONDS - 1), Err(Refusal::Full), "it could be slow");
    let later = NOW + ROOM_SECONDS;
    assert_eq!(relay.clean_up(later), Ok(0));
    assert_eq!(relay.totals(later), Ok(Totals::default()));
    assert_eq!(relay.status(&one, first.id(), later), Err(Refusal::NotFound));
    second.arrive(&mut relay, 1, later).unwrap();
    // It isn't over, so it can come once there's room.
    assert_eq!(first.arrive(&mut relay, 1, later), Err(Refusal::Full));
    relay.cancel(&one, second.id(), later).unwrap();
    first.send(&mut relay, &disk, 1, later).unwrap();
}

#[test]
fn a_slow_upload_keeps_its_room() {
    let log = two_devices();
    let (mut relay, disk, ..) = with_identity(&log, Limits { identity_bytes: 300 * MIB, ..limits() });
    let upload = Upload::new(&log, 1, 250 * MIB);
    let mut now = NOW;
    for number in 0..=upload.preamble.parts() {
        let Ok(Arrival::Read(ticket)) = upload.arrive(&mut relay, number, now) else { panic!() };
        // About as long as the slowest part takes.
        for _ in 0..70 {
            now += 60;
            relay.clean_up(now).unwrap();
            assert_eq!(Upload::new(&log, 2, 50 * MIB).arrive(&mut relay, 1, now), Err(Refusal::Full));
        }
        disk.0.borrow_mut().1.push(upload.id());
        relay.part_saved(&ticket, (number == 0).then_some(&upload.offer), now).unwrap();
    }
    assert_eq!(relay.totals(now).unwrap().own.stored.0, 1);
}

#[test]
fn a_paused_upload_goes_on_or_starts_over() {
    let log = two_devices();
    let (mut relay, disk, one, _) = with_identity(&log, Limits { identity_bytes: 300 * MIB, ..limits() });
    let mut preamble = Upload::new(&log, 1, 200 * MIB).preamble;
    preamble.expires_at = NOW + 30 * DAY;
    let upload = Upload::with(preamble, 2);
    upload.send(&mut relay, &disk, 1, NOW).unwrap();

    // The phone was off for some days. What's here stays, and only that takes room.
    let back = NOW + 6 * DAY;
    relay.clean_up(back).unwrap();
    assert_eq!(relay.totals(back).unwrap().reserved_bytes, 64 * MIB);
    assert_eq!(relay.status(&one, upload.id(), back), Ok(RelayStatus::Uploading(vec![0, 2, 3, 4])));
    let other = Upload::new(&log, 2, 200 * MIB);
    other.arrive(&mut relay, 1, back).unwrap();
    assert_eq!(upload.arrive(&mut relay, 2, back), Err(Refusal::Full));
    relay.cancel(&one, other.id(), back).unwrap();
    upload.send(&mut relay, &disk, 2, back).unwrap();
    assert_eq!(other.arrive(&mut relay, 1, back), Err(Refusal::Gone));
    assert_eq!(Upload::new(&log, 3, 200 * MIB).arrive(&mut relay, 1, back), Err(Refusal::Full), "it has its room again");

    // It didn't come back for a week.
    relay.clean_up(back + 7 * DAY - 1).unwrap();
    assert!(relay.status(&one, upload.id(), back).is_ok());
    let much_later = back + 7 * DAY;
    relay.clean_up(much_later).unwrap();
    assert_eq!(relay.status(&one, upload.id(), much_later), Err(Refusal::NotFound));
    assert!(disk.0.borrow().1.is_empty());
    for number in 0..=upload.preamble.parts() {
        upload.send(&mut relay, &disk, number, much_later).unwrap();
    }
    // A complete file waits until its own time is up.
    relay.clean_up(much_later + 10 * DAY).unwrap();
    assert_eq!(relay.status(&one, upload.id(), much_later), Ok(RelayStatus::Stored));
}

#[test]
fn receipts_must_be_genuine() {
    let log = enroll(&two_devices(), 3, Policy::UNRESTRICTED);
    let (mut relay, disk, one, two) = with_identity(&log, limits());
    let upload = Upload::new(&log, 7, MIB);
    upload.send_all(&mut relay, &disk);
    let receipt = upload.receipt(Outcome::Delivered, 2);
    assert_eq!(relay.answer(&one, upload.id(), &receipt, NOW), Err(Refusal::NotFound), "not the recipient");
    let three = Session { device: id(3), ..one };
    assert_eq!(relay.answer(&three, upload.id(), &upload.receipt(Outcome::Delivered, 3), NOW), Err(Refusal::NotFound));
    let mut forged = receipt.clone();
    let last = forged.len() - 1;
    forged[last] ^= 1;
    assert_eq!(relay.answer(&two, upload.id(), &forged, NOW), Err(Refusal::Unauthorized));
    let other = Upload { offer: vec![1], ..upload.clone() };
    assert_eq!(relay.answer(&two, upload.id(), &other.receipt(Outcome::Delivered, 2), NOW), Err(Refusal::Malformed));
    assert_eq!(relay.status(&one, upload.id(), NOW), Ok(RelayStatus::Stored));
}

#[test]
fn a_crash_leaves_nothing_behind() {
    let log = two_devices();
    let (mut relay, disk, one, _) = with_identity(&log, limits());
    let [kept, ended] = [1, 2].map(|n| Upload::new(&log, n, MIB));
    kept.send_all(&mut relay, &disk);
    ended.send_all(&mut relay, &disk);
    relay.cancel(&one, ended.id(), NOW).unwrap();
    disk.0.borrow_mut().1.extend([ended.id(), TransferId([9; 16])]);
    assert_eq!(relay.remove_leftovers(), Ok(0));
    assert_eq!(disk.0.borrow().1, [kept.id(); 2]);

    // Restoring only the records leaves transfers without parts. The sender has to learn that.
    disk.0.borrow_mut().1.clear();
    assert_eq!(relay.remove_leftovers(), Ok(1));
    assert_eq!(relay.status(&one, kept.id(), NOW), Err(Refusal::NotFound));
}

#[test]
fn a_removed_device_leaves_no_unfinished_uploads() {
    let log = enroll(&two_devices(), 3, Policy::UNRESTRICTED);
    let (mut relay, disk, ..) = with_identity(&log, limits());
    let [unfinished, stored] = [1, 2].map(|n| Upload::new(&log, n, MIB));
    unfinished.send(&mut relay, &disk, 0, NOW).unwrap();
    stored.send_all(&mut relay, &disk);
    relay.add_entries(log.id(), &entries(&revoke(&log, 1, Some(2)), 3)).unwrap();
    assert_eq!(relay.clean_up(NOW), Ok(0));
    assert_eq!(disk.0.borrow().1, [stored.id(); 2], "what it sent before still arrives");
    let totals = relay.totals(NOW).unwrap();
    assert_eq!((totals.own.uploading.0, totals.own.stored.0), (0, 1));
}

#[test]
fn nobody_sets_an_end_that_never_comes() {
    let log = two_devices();
    let (mut relay, ..) = with_identity(&log, limits());
    let ending = |expires_at| Upload::with(Preamble { expires_at, ..Upload::new(&log, 1, MIB).preamble }, 2);
    assert_eq!(ending(NOW + 32 * 86400).arrive(&mut relay, 0, NOW), Err(Refusal::Malformed));
    assert!(ending(NOW + 30 * 86400).arrive(&mut relay, 0, NOW).is_ok());
}

/// Device `by` asks for a part, with a header that names device `n`.
fn fetch(relay: &Tested, identity: EntryHash, (n, by): (u8, u8), upload: &Upload, part: u64, (until, now): (u64, u64)) -> Result<Part, Refusal> {
    let fetch = Fetch { identity, device: id(n), transfer: upload.id(), part, until };
    let header = encode_fetch(&fetch, &sign_with(3 * by, &fetch_to_sign(ADDRESS, &fetch)));
    relay.fetch(upload.id(), part, &header, now).map(|(session, part)| {
        assert_eq!(session, Session { identity, device: id(n) });
        part
    })
}

#[test]
fn a_phone_downloads_parts_with_requests_from_before() {
    let log = enroll(&two_devices(), 3, Policy::UNRESTRICTED);
    let (mut relay, disk, one, two) = with_identity(&log, limits());
    let upload = Upload::new(&log, 7, 130 * MIB);
    upload.send_all(&mut relay, &disk);
    let end = NOW + DAY;
    let get = |relay: &Tested, part, until, now| fetch(relay, log.id(), (2, 2), &upload, part, (until, now));
    assert_eq!(get(&relay, 1, end, NOW), Err(Refusal::Conflict), "not claimed");
    assert_eq!(relay.claim(&two, upload.id(), true, NOW), Ok(end));
    assert_eq!(relay.claim(&two, upload.id(), false, NOW + 5), Ok(end), "never shorter");
    for now in [NOW, NOW, end - 1] {
        for number in 1..=3 {
            let part = get(&relay, number, end, now).unwrap();
            assert_eq!((part.number, part.bytes, part.hash), (number, upload.part(number).bytes, upload.part(number).hash));
        }
    }
    assert_eq!(get(&relay, 4, end, NOW), Err(Refusal::NotFound));
    assert_eq!(get(&relay, 0, end, NOW), Err(Refusal::Malformed), "the offer needs an ordinary request");
    assert_eq!(get(&relay, 1, end, end), Err(Refusal::Conflict), "lapsed");

    // The times in the header.
    assert_eq!(get(&relay, 1, NOW + 9, NOW + 9).map(|part| part.number), Ok(1));
    assert_eq!(get(&relay, 1, NOW + 9, NOW + 10), Err(Refusal::Conflict));
    assert!(get(&relay, 1, NOW + DAY + 300, NOW).is_ok());
    assert_eq!(get(&relay, 1, NOW + DAY + 301, NOW), Err(Refusal::WrongTime));

    // Nobody else, whatever they sign.
    assert_eq!(fetch(&relay, log.id(), (2, 3), &upload, 1, (end, NOW)), Err(Refusal::Unauthorized), "signed by another device");
    assert_eq!(fetch(&relay, log.id(), (3, 3), &upload, 1, (end, NOW)), Err(Refusal::NotFound), "for itself");
    assert_eq!(fetch(&relay, log.id(), (1, 1), &upload, 1, (end, NOW)), Err(Refusal::NotFound), "the sender");
    assert_eq!(fetch(&relay, log.id(), (9, 9), &upload, 1, (end, NOW)), Err(Refusal::Unauthorized), "unknown");
    assert_eq!(fetch(&relay, EntryHash([9; 32]), (2, 2), &upload, 1, (end, NOW)), Err(Refusal::Unauthorized));

    // Only this part of this transfer, at this relay.
    let good = Fetch { identity: log.id(), device: id(2), transfer: upload.id(), part: 1, until: end };
    let signed = |signed: &Fetch, relay: &str| encode_fetch(&good, &sign_with(6, &fetch_to_sign(relay, signed)));
    let header = signed(&good, ADDRESS);
    assert!(relay.fetch(upload.id(), 1, &header, NOW).is_ok());
    assert_eq!(relay.fetch(upload.id(), 2, &header, NOW), Err(Refusal::Malformed));
    assert_eq!(relay.fetch(TransferId([8; 16]), 1, &header, NOW), Err(Refusal::Malformed));
    assert_eq!(relay.fetch(upload.id(), 1, &header[1..], NOW), Err(Refusal::Malformed));
    assert_eq!(relay.fetch(upload.id(), 1, &signed(&good, "https://other.example"), NOW), Err(Refusal::Unauthorized));
    assert_eq!(relay.fetch(upload.id(), 1, &signed(&Fetch { until: end - 1, ..good }, ADDRESS), NOW), Err(Refusal::Unauthorized));

    // An ordinary request's signature is of no use here, nor the other way round.
    let caller = Caller { identity: log.id(), device: id(2), time: NOW, nonce: [1; 16] };
    let path = format!("/v2/transfers/{}/parts/1", "07".repeat(16));
    let request = Request { relay: ADDRESS, method: "GET", path: &path, body: [0; 32] };
    let other = encode_fetch(&good, &sign_with(6, &request_to_sign(&request, &caller)));
    assert_eq!(relay.fetch(upload.id(), 1, &other, NOW), Err(Refusal::Unauthorized));

    // Giving up and the receipt both end it.
    relay.release(&two, upload.id()).unwrap();
    assert_eq!(get(&relay, 1, end, NOW), Err(Refusal::Conflict));
    relay.claim(&two, upload.id(), true, NOW).unwrap();
    assert_eq!(relay.cancel(&one, upload.id(), NOW), Err(Refusal::Conflict));
    relay.answer(&two, upload.id(), &upload.receipt(Outcome::Delivered, 2), NOW).unwrap();
    assert_eq!(get(&relay, 1, end, NOW), Err(Refusal::Gone));
}

#[test]
fn parts_stop_when_a_device_may_no_longer_have_them() {
    const ALL: Policy = Policy::UNRESTRICTED;
    type Limit = fn(&IdentityLog) -> IdentityLog;
    let changes: [(Limit, Refusal); 3] = [
        (|log| revoke(log, 2, Some(1)), Refusal::Removed),
        (|log| and(log, Change::SetPolicy { device: id(2), policy: Policy { may_receive: false, ..ALL } }, &[Some(1)]), Refusal::Forbidden),
        (|log| and(log, Change::SetPolicy { device: id(2), policy: Policy { may_use_relay: false, ..ALL } }, &[Some(1)]), Refusal::Forbidden),
    ];
    for (change, refusal) in changes {
        let log = two_devices();
        let (mut relay, disk, _, two) = with_identity(&log, limits());
        let upload = Upload::new(&log, 7, MIB);
        upload.send_all(&mut relay, &disk);
        relay.claim(&two, upload.id(), true, NOW).unwrap();
        assert!(fetch(&relay, log.id(), (2, 2), &upload, 1, (NOW + DAY, NOW)).is_ok());
        relay.add_entries(log.id(), &entries(&change(&log), 2)).unwrap();
        assert_eq!(fetch(&relay, log.id(), (2, 2), &upload, 1, (NOW + DAY, NOW)), Err(refusal));
    }
}

#[test]
fn a_claim_for_the_background_ends_soon_after_the_transfer() {
    let log = enroll(&two_devices(), 3, Policy::UNRESTRICTED);
    let (mut relay, disk, _, two) = with_identity(&log, Limits { lifetime: 2 * DAY, ..limits() });
    let mut upload = Upload::new(&log, 7, MIB);
    upload.preamble.expires_at = NOW + HOUR;
    let upload = Upload::with(upload.preamble, 2);
    upload.send_all(&mut relay, &disk);
    let end = NOW + HOUR + 600;
    assert_eq!(relay.claim(&two, upload.id(), true, NOW), Ok(end));
    assert_eq!(relay.clean_up(end - 1), Ok(0));
    assert!(fetch(&relay, log.id(), (2, 2), &upload, 1, (end, end - 1)).is_ok());
    assert_eq!(relay.claim(&two, upload.id(), true, NOW + HOUR), Err(Refusal::Gone), "no more time");
    assert_eq!(fetch(&relay, log.id(), (2, 2), &upload, 1, (end, end)), Err(Refusal::Gone));
    assert_eq!(relay.clean_up(end), Ok(1));
}
