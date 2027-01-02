//! An owner deletes the identity.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, dead_code)]

mod common;
use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use common::*;
use sha2::{Digest as _, Sha256};

const ANA: u8 = 100;

fn delete(relay: &mut Tested, log: &IdentityLog, n: u8, by: u8, time: u64, nonce: u8) -> Result<Deleted, Refusal> {
    relay.delete_identity(log.id(), &deletion_proof(log.id(), n, by, time, [nonce; 16]), NOW)
}

/// A relay with devices 1 and 2, a drop, notes, people, prekeys, tokens, and files in every state.
fn full() -> (Tested, Disk, IdentityLog) {
    let log = two_devices();
    let (mut relay, disk, one, two) = with_identity(&log, limits());
    relay.turn_on_push(Service::Apple);
    let to_ana = drop_id(ANA);
    relay.make_drop(&one, to_ana, &encode_new_drop(&public(ANA))).unwrap();
    relay.save_push_token(&two, id(2), Service::Apple, &encode_push_token(&[7; 32]), NOW).unwrap();
    for n in [1, 2, 3] {
        Upload::new(&log, n, 100).send_all(&mut relay, &disk);
    }
    relay.claim(&two, TransferId([1; 16]), false, NOW).unwrap();
    relay.cancel(&one, TransferId([2; 16]), NOW).unwrap();
    Upload::new(&log, 4, 100).send(&mut relay, &disk, 1, NOW).unwrap();
    Upload::from_person(&log, 5, 100, ANA, &[2]).send_all(&mut relay, &disk);
    Upload::for_any(&log, 6, 100, &[2]).send_all(&mut relay, &disk);
    let ana = Side::Visitor(Visitor { drop: to_ana });
    relay.replace_people(&one, &encode_people_update(&PeopleUpdate { previous: None, list: vec![5; 100] })).unwrap();
    let prekeys = encode_prekeys(&UnsignedPrekeys { device: id(2), sender: id(1), time: NOW, is_fallback: false, keys: vec![sealing(50)] });
    relay.publish_prekeys(&two, &encode_signed_prekeys(&prekeys, &sign_with(6, &prekeys_to_sign(&prekeys)))).unwrap();
    relay.leave_note(&ana, to_ana, NoteSlot([1; 16]), b"hers", NOW).unwrap();
    let sizes = relay.store().sizes();
    assert!(sizes[1] == 0 && sizes.iter().filter(|size| **size > 0).count() == 8, "something of everything but invites: {sizes:?}");
    (relay, disk, log)
}

#[test]
fn nothing_stays_of_a_deleted_identity() {
    let (mut relay, disk, log) = full();
    // Somebody else, who must not notice.
    relay.invite(&[3; 16], NOW).unwrap();
    let other = started(5);
    let session = register(&mut relay, &other, 5, [3; 16], 50).unwrap();

    let gone = delete(&mut relay, &log, 1, 5, NOW, 60).unwrap();
    assert_eq!(gone.open, 5, "one was cancelled before");
    assert_eq!(gone.devices.len(), 2);
    assert!(disk.0.borrow().1.is_empty());
    assert!(relay.usage(&session).is_ok());

    // It's as if the other one had always been alone here.
    let (mut alone, _) = relay_with(limits());
    alone.invite(&[3; 16], NOW).unwrap();
    register(&mut alone, &other, 5, [3; 16], 50).unwrap();
    assert_eq!(relay.store().sizes(), alone.store().sizes());
    assert_eq!(relay.store().log(log.id()).unwrap(), None);
}

#[test]
fn everyone_hears_what_a_stranger_hears() {
    let (mut relay, disk, log) = full();
    // Somebody nobody here has ever heard of.
    let stranger = started(6);
    let tickets = [Upload::new(&log, 8, 100), Upload::from_person(&log, 9, 100, ANA, &[2])].map(|upload| {
        let Arrival::Read(ticket) = upload.arrive(&mut relay, 0, NOW).unwrap() else { panic!() };
        (ticket, upload)
    });
    delete(&mut relay, &log, 2, 8, NOW, 60).unwrap();

    let get = ("GET", "/v2/inbox", b"".as_slice());
    for (log, n) in [(&log, 1), (&log, 2), (&stranger, 6)] {
        let sent = proof(log.id(), n, NOW, 70 + n, get);
        assert_eq!(relay.check(&sent, get.0, get.1, get.2, NOW), Err(Refusal::Unauthorized));
        assert_eq!(relay.may_call(&sent, NOW), Err(Refusal::Unauthorized));
        assert_eq!(relay.has_identity(log.id()), Err(Refusal::NotFound));
        assert_eq!(relay.add_entries(log.id(), &entries(log, 0)), Err(Refusal::NotFound));
        assert_eq!(register(&mut relay, log, n, [1; 16], 80 + n), Err(Refusal::BadInvite));
        assert_eq!(delete(&mut relay, log, n, 3 * n + 2, NOW, 90 + n), Err(Refusal::Unauthorized));
        let recovery = Sha256::digest(log.recovery().signing_key.as_bytes()).into();
        let signature = sign_with(RECOVERY, &recovery_to_sign(ADDRESS, &recovery, 0, NOW));
        assert_eq!(relay.recover(recovery, 0, &encode_recovery(NOW, &signature), NOW), Err(Refusal::NotFound));
        let upload = Upload::new(log, 20 + n, 100);
        assert_eq!(upload.arrive(&mut relay, 0, NOW), Err(Refusal::Unauthorized));
    }
    for drop in [ANA, ANA + 1] {
        let sent = drop_proof(drop, NOW, [drop; 16], get);
        assert_eq!(relay.check_visitor(&sent, get.0, get.1, get.2, NOW), Err(Refusal::Unauthorized));
        assert_eq!(relay.may_visit(&sent, NOW), Err(Refusal::Unauthorized));
        assert_eq!(Upload::from_person(&log, drop, 100, drop, &[2]).arrive(&mut relay, 0, NOW), Err(Refusal::Unauthorized));
    }
    // What was still arriving, or waiting for news.
    for (ticket, upload) in &tickets {
        assert_eq!(relay.part_saved(ticket, Some(&upload.offer), NOW), Err(Refusal::Unauthorized));
    }
    let session = Session { identity: log.id(), device: id(2) };
    assert_eq!(relay.inbox(&session, 0, NOW).err(), Some(Refusal::Unauthorized));
    assert_eq!(relay.payload(&session, TransferId([1; 16]), NOW).err(), Some(Refusal::Unauthorized));
    assert_eq!(relay.drop_status(&(&Visitor { drop: drop_id(ANA) }).into(), drop_id(ANA), 0).err(), Some(Refusal::Unauthorized));
    assert!(matches!(relay.next_push(Service::Apple, NOW + 60), Ok(NextPush::Nothing)));
    assert_eq!(relay.clean_up(NOW + 60), Ok(0));
    assert!(disk.0.borrow().1.is_empty());
}

#[test]
fn only_the_admin_key_of_a_device_without_limits_deletes() {
    let limited = Policy { may_receive: false, ..Policy::UNRESTRICTED };
    let log = enroll(&enroll(&two_devices(), 3, Policy::UNRESTRICTED), 4, limited);
    let (mut relay, _, _, _) = with_identity(&log, limits());
    relay.add_entries(log.id(), &entries(&revoke(&log, 3, Some(1)), 4)).unwrap();
    // Device 1 has keys 3 to 5, and the last one is its admin key.
    for by in [3, 4, 8, RECOVERY] {
        assert_eq!(delete(&mut relay, &log, 1, by, NOW, by), Err(Refusal::Unauthorized), "key {by}");
    }
    assert_eq!(delete(&mut relay, &log, 3, 11, NOW, 60), Err(Refusal::Removed));
    assert_eq!(delete(&mut relay, &log, 3, 9, NOW, 60), Err(Refusal::Unauthorized), "only the device itself is told");
    assert_eq!(delete(&mut relay, &log, 4, 14, NOW, 60), Err(Refusal::Forbidden));
    assert_eq!(delete(&mut relay, &log, 9, 29, NOW, 60), Err(Refusal::Unauthorized));
    for time in [NOW - 301, NOW + 301] {
        assert_eq!(delete(&mut relay, &log, 1, 5, time, 60), Err(Refusal::WrongTime));
    }
    // For another identity than the path says, for another relay, or signed as another request.
    let proof = deletion_proof(log.id(), 1, 5, NOW, [61; 16]);
    assert_eq!(relay.delete_identity(started(6).id(), &proof, NOW), Err(Refusal::Malformed));
    let caller = Caller { identity: log.id(), device: id(1), time: NOW, nonce: [62; 16] };
    let elsewhere = encode_caller(&caller, &sign_with(5, &deletion_to_sign("https://other.example", &caller)));
    assert_eq!(relay.delete_identity(log.id(), &elsewhere, NOW), Err(Refusal::Unauthorized));
    let request = Request { relay: ADDRESS, method: "DELETE", path: "/v2/identities", body: Sha256::digest(b"").into() };
    let other = encode_caller(&caller, &sign_with(5, &request_to_sign(&request, &caller)));
    assert_eq!(relay.delete_identity(log.id(), &other, NOW), Err(Refusal::Unauthorized));
    assert!(relay.has_identity(log.id()).is_ok());
    assert!(delete(&mut relay, &log, 1, 5, NOW, 60).is_ok());
}

#[test]
fn a_deletion_cant_be_repeated_after_coming_back() {
    let (mut relay, _, log) = full();
    let sent = deletion_proof(log.id(), 1, 5, NOW + 300, [60; 16]);
    relay.delete_identity(log.id(), &sent, NOW).unwrap();
    relay.invite(&[2; 16], NOW).unwrap();
    register(&mut relay, &log, 1, [2; 16], 61).unwrap();
    assert_eq!(relay.delete_identity(log.id(), &sent, NOW), Err(Refusal::Replayed));
    assert_eq!(relay.delete_identity(log.id(), &sent, NOW + 600), Err(Refusal::Replayed));
    assert_eq!(relay.delete_identity(log.id(), &sent, NOW + 601), Err(Refusal::WrongTime));
    let session = Session { identity: log.id(), device: id(2) };
    assert!(relay.inbox(&session, 0, NOW).unwrap().0.waiting.is_empty(), "it starts with nothing");
}
