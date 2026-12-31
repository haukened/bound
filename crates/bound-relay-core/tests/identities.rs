//! Who gets in, and what the relay keeps about them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, dead_code)]

mod common;
use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use common::*;
use sha2::{Digest, Sha256};

fn read(bytes: Vec<u8>) -> Vec<Entry> {
    decode_log_entries(&bytes).unwrap().entries
}

#[test]
fn an_invite_lets_one_identity_in() {
    let (mut relay, _) = relay_with(limits());
    let log = two_devices();
    assert_eq!(register(&mut relay, &log, 1, [1; 16], 1), Err(Refusal::BadInvite));
    relay.invite(&[1; 16], NOW).unwrap();
    relay.invite(&[2; 16], NOW - 86400).unwrap();
    assert_eq!(register(&mut relay, &log, 1, [2; 16], 2), Err(Refusal::BadInvite), "too old");
    // Someone who isn't in the log can't use it up.
    assert_eq!(register(&mut relay, &log, 9, [1; 16], 3), Err(Refusal::Unauthorized));
    let session = register(&mut relay, &log, 1, [1; 16], 4).unwrap();
    assert_eq!(read(relay.log_from(&session, 1).unwrap()), log.entries()[1..]);
    // The answer can be lost, so the same identity may try again.
    assert_eq!(register(&mut relay, &log, 2, [1; 16], 5), Ok(Session { device: id(2), ..session }));
    assert_eq!(register(&mut relay, &started(4), 4, [1; 16], 6), Err(Refusal::BadInvite), "used");
}

#[test]
fn registering_twice_at_the_same_moment_works() {
    let (mut relay, _) = relay_with(limits());
    let log = two_devices();
    relay.invite(&[1; 16], NOW).unwrap();
    relay.invite(&[2; 16], NOW).unwrap();
    let path = "/v2/identities";
    let bodies = [1, 1, 2].map(|code| encode_registration(&[code; 16], &encode_log(log.entries())));
    let proofs = [1, 2, 3].map(|nonce| proof(log.id(), 1, NOW, nonce, ("POST", path, &bodies[usize::from(nonce) - 1])));
    let started: Vec<_> = proofs
        .iter()
        .zip(&bodies)
        .map(|(proof, body)| relay.start_registration(proof, path, body, Sha256::digest(body).into(), NOW).unwrap())
        .collect();
    for started in &started {
        let Registration::New(new) = started else { panic!("known already") };
        let session = relay.finish_registration(new, &new.check().unwrap(), path, NOW).unwrap();
        assert_eq!(session, Session { identity: log.id(), device: id(1) });
    }
    // The second invite is still good.
    assert_eq!(register(&mut relay, &common::started(9), 9, [2; 16], 4).map(|session| session.device), Ok(id(9)));
}

#[test]
fn only_a_devices_own_fresh_requests_count() {
    let log = two_devices();
    let (mut relay, _, session, _) = with_identity(&log, limits());
    let get = ("GET", "/v2/inbox", b"".as_slice());
    let mut check = |n, time, nonce, request, now| relay.check(&proof(log.id(), n, time, nonce, request), get.0, get.1, get.2, now);
    assert_eq!(check(1, NOW, 10, get, NOW), Ok(session));
    assert_eq!(check(1, NOW, 10, get, NOW), Err(Refusal::Replayed));
    assert_eq!(check(2, NOW, 10, get, NOW).map(|s| s.device), Ok(id(2)), "each device counts for itself");
    assert_eq!(check(3, NOW, 11, get, NOW), Err(Refusal::Unauthorized));
    for other in [("PUT", get.1, get.2), (get.0, "/v2/inbox?wait=60", get.2), (get.0, get.1, b"x".as_slice())] {
        assert_eq!(check(1, NOW, 12, other, NOW), Err(Refusal::Unauthorized));
    }
    assert_eq!(check(1, NOW, 13, get, NOW + 301), Err(Refusal::WrongTime));
    assert_eq!(check(1, NOW + 301, 13, get, NOW), Err(Refusal::WrongTime));
    // It's remembered for as long as it could be repeated.
    assert_eq!(check(1, NOW + 300, 14, get, NOW), Ok(session));
    assert_eq!(check(1, NOW + 300, 14, get, NOW + 600), Err(Refusal::Replayed));
    assert_eq!(check(1, NOW + 300, 14, get, NOW + 601), Err(Refusal::WrongTime));
}

#[test]
fn a_busy_device_leaves_the_others_their_requests() {
    let log = two_devices();
    let (mut relay, _, one, _) = with_identity(&log, limits());
    let mut ask = |n, number: u32, (method, path, body): (&str, &str, &[u8])| {
        let mut nonce = [7; 16];
        nonce[..4].copy_from_slice(&number.to_be_bytes());
        relay.check(&long_proof(log.id(), n, NOW, nonce, (method, path, body)), method, path, body, NOW)
    };
    let inbox = ("GET", "/v2/inbox", b"".as_slice());
    assert!((0..5000).all(|number| ask(2, number, inbox).is_ok()));
    assert_eq!(ask(2, 5000, inbox), Err(Refusal::TooMany));
    // The other one can still remove it.
    let removed = entries(&revoke(&log, 2, Some(1)), 2);
    assert_eq!(ask(1, 0, ("POST", "/v2/identities/log", &removed)), Ok(one));
    assert_eq!(relay.add_entries(log.id(), &removed), Ok(true));
}

#[test]
fn a_log_that_changed_meanwhile_is_merged_again() {
    let log = two_devices();
    let (mut relay, _, one, _) = with_identity(&log, limits());
    let ours = relay.known_log(log.id()).unwrap();
    let merged = |ours: &IdentityLog, body: &[u8]| merge_entries(ours, &check_entries(ours, body).unwrap().unwrap());
    let third = enroll(&log, 3, Policy::UNRESTRICTED);
    let recovered = and(&log, Change::Enroll { device: device(4), policy: Policy::UNRESTRICTED }, &[None, Some(4)]);
    let [by_device, by_recovery] = [&third, &recovered].map(|longer| merged(&ours, &entries(longer, 2)).unwrap().unwrap());
    assert_eq!(relay.replace_log(&ours, &by_device), Ok(true));
    // Both were worked out from the same log. The second doesn't undo the first.
    assert_eq!(relay.replace_log(&ours, &by_recovery), Ok(false));
    assert_eq!(read(relay.log_from(&one, 0).unwrap()), third.entries());
    let ours = relay.known_log(log.id()).unwrap();
    let by_recovery = merged(&ours, &entries(&recovered, 2)).unwrap().unwrap();
    assert_eq!(relay.replace_log(&ours, &by_recovery), Ok(true));
    assert_eq!(read(relay.log_from(&one, 0).unwrap()), recovered.entries());
    // What it overruled is refused.
    let ours = relay.known_log(log.id()).unwrap();
    assert_eq!(merged(&ours, &entries(&third, 2)), Err(Refusal::Conflict));
}

#[test]
fn the_recovery_key_vouches_for_entries() {
    let log = two_devices();
    let recovered = and(&log, Change::Enroll { device: device(4), policy: Policy::UNRESTRICTED }, &[None, Some(4)]);
    for from in 0..=2 {
        assert!(are_vouched_for(&log, &entries(&recovered, from)) && are_vouched_for(&recovered, &entries(&recovered, from)));
    }
    assert!(!are_vouched_for(&log, &entries(&enroll(&log, 3, Policy::UNRESTRICTED), 0)), "a device signed that");
    assert!(!are_vouched_for(&log, &entries(&recovered, 3)), "something is missing before that");
    assert!(!are_vouched_for(&log, b"x"));
    // Neither a wrong signature nor another one for the same entry counts.
    let unsigned = UnsignedEntry::new(recovered.entries()[2].content().clone());
    let wrong = Signed { by: Signer::Recovery, signature: sign_with(1, unsigned.signed_bytes()) };
    let right = Signed { by: Signer::Recovery, signature: sign_with(RECOVERY, unsigned.signed_bytes()) };
    let with = |signed: Signed| {
        let entry = UnsignedEntry::new(recovered.entries()[2].content().clone()).with_signatures(vec![signed]);
        encode_log_entries(&LogEntries { first: 2, is_last: true, entries: vec![entry] })
    };
    assert!(!are_vouched_for(&log, &with(wrong)));
    assert!(are_vouched_for(&log, &with(right.clone())) && !are_vouched_for(&recovered, &with(right)));
}

#[test]
fn logs_follow_the_devices() {
    let log = two_devices();
    let (mut relay, _, one, two) = with_identity(&log, limits());
    let longer = enroll(&log, 3, Policy::UNRESTRICTED);
    assert_eq!(relay.add_entries(log.id(), &entries(&longer, 2)), Ok(true));
    assert_eq!(relay.add_entries(log.id(), &entries(&longer, 0)), Ok(false));
    assert_eq!(read(relay.log_from(&one, 0).unwrap()), longer.entries());
    assert_eq!(relay.log_from(&one, 4), Err(Refusal::NotFound));

    // Another version from before, and one that starts after what's here.
    let split = enroll(&log, 4, Policy::UNRESTRICTED);
    assert_eq!(relay.add_entries(log.id(), &entries(&split, 2)), Err(Refusal::Conflict));
    let split = enroll(&split, 5, Policy::UNRESTRICTED);
    assert_eq!(relay.add_entries(log.id(), &entries(&split, 3)), Err(Refusal::Conflict));
    assert_eq!(relay.add_entries(started(4).id(), &entries(&split, 3)), Err(Refusal::NotFound));

    // The recovery key overrules what's here. A removed device is refused and learns why.
    let settled = revoke(&log, 2, None);
    relay.add_entries(log.id(), &entries(&settled, 2)).unwrap();
    assert_eq!(relay.log_from(&two, 0), Err(Refusal::Removed));
    let get = ("GET", "/", b"".as_slice());
    assert_eq!(relay.check(&proof(log.id(), 2, NOW, 9, get), get.0, get.1, get.2, NOW), Err(Refusal::Removed));

    let hash = Sha256::digest(public(RECOVERY).as_bytes()).into();
    // Only the recovery key itself gets the log. A removed device knows the hash too.
    let ask = |by, from, time| encode_recovery(time, &sign_with(by, &recovery_to_sign(ADDRESS, &hash, from, time)));
    assert_eq!(read(relay.recover(hash, 0, &ask(RECOVERY, 0, NOW), NOW).unwrap()), settled.entries());
    assert_eq!(relay.recover(hash, 0, &ask(6, 0, NOW), NOW), Err(Refusal::Unauthorized));
    assert_eq!(relay.recover(hash, 1, &ask(RECOVERY, 0, NOW), NOW), Err(Refusal::Unauthorized));
    assert_eq!(relay.recover(hash, 0, &ask(RECOVERY, 0, NOW - 301), NOW), Err(Refusal::WrongTime));
    assert_eq!(relay.recover(hash, 0, b"", NOW), Err(Refusal::Malformed));
    assert_eq!(relay.recover([0; 32], 0, &ask(RECOVERY, 0, NOW), NOW), Err(Refusal::NotFound));
}

#[test]
fn devices_leave_prekeys_for_each_other() {
    let log = enroll(&two_devices(), 3, Policy::UNRESTRICTED);
    let (mut relay, _, one, two) = with_identity(&log, limits());
    let batch = |from: u8, to: u8, time, is_fallback| {
        let bytes = encode_prekeys(&UnsignedPrekeys { device: id(from), sender: id(to), time, is_fallback, keys: vec![sealing(50)] });
        encode_signed_prekeys(&bytes, &sign_with(3 * from, &prekeys_to_sign(&bytes)))
    };
    let left = |relay: &Tested| relay.inbox(&two, 0, NOW).unwrap().0.prekeys.into_iter().find(|(device, _)| *device == id(1)).unwrap().1;
    assert_eq!(left(&relay), PrekeysLeft { one_time: 0, fallback: None });
    relay.publish_prekeys(&two, &batch(2, 1, NOW, false)).unwrap();
    relay.publish_prekeys(&two, &batch(2, 1, NOW, true)).unwrap();
    assert_eq!(left(&relay), PrekeysLeft { one_time: 1, fallback: Some(NOW) });

    // If the answer is lost, the next one is the same. But the relay asks for more.
    let both = vec![batch(2, 1, NOW, false), batch(2, 1, NOW, true)];
    assert_eq!(relay.fetch_prekeys(&one, id(2)), Ok(both.clone()));
    assert_eq!(relay.fetch_prekeys(&one, id(2)), Ok(both));
    assert_eq!(left(&relay), PrekeysLeft { one_time: 0, fallback: Some(NOW) });
    assert_eq!(relay.fetch_prekeys(&Session { device: id(3), ..one }, id(2)), Ok(vec![]), "they're not for device 3");

    assert_eq!(relay.publish_prekeys(&one, &batch(2, 3, NOW, false)), Err(Refusal::Forbidden), "not its own");
    assert_eq!(relay.publish_prekeys(&two, &batch(2, 9, NOW, false)), Err(Refusal::Forbidden), "for a stranger");
    relay.add_entries(log.id(), &entries(&revoke(&log, 2, Some(1)), 3)).unwrap();
    assert_eq!(relay.fetch_prekeys(&one, id(2)), Err(Refusal::NotFound));
}

#[test]
fn another_identity_cant_claim_a_device() {
    let log = two_devices();
    let (mut relay, _, one, two) = with_identity(&log, limits());
    let bytes = encode_prekeys(&UnsignedPrekeys { device: id(2), sender: id(1), time: NOW, is_fallback: false, keys: vec![sealing(50)] });
    let batch = encode_signed_prekeys(&bytes, &sign_with(6, &prekeys_to_sign(&bytes)));
    relay.publish_prekeys(&two, &batch).unwrap();

    // Someone else tries to add a device that has our device's public key.
    relay.invite(&[2; 16], NOW).unwrap();
    let theirs = started(4);
    register(&mut relay, &theirs, 4, [2; 16], 1).unwrap();
    let stolen = Device { admin_key: public(100), agreement_key: sealing(101), ..device(2) };
    let enrolled = entry(Some(&theirs), Change::Enroll { device: stolen, policy: Policy::UNRESTRICTED }, &[Some(4)]);
    let own = Signed { by: Signer::Device(id(2)), signature: sign_with(100, enrolled.signed_bytes()) };
    let content = enrolled.content().clone();
    let unsigned = UnsignedEntry::new(content.clone());
    let proof = Signed { by: Signer::NewDevice, signature: sign_with(100, &unsigned.device_to_sign()) };
    let without = [enrolled.signatures(), &[own]].concat();
    for signatures in [without.clone(), [&without[..], &[proof]].concat()] {
        let claims = UnsignedEntry::new(content.clone()).with_signatures(signatures);
        let body = encode_log_entries(&LogEntries { first: 1, is_last: true, entries: vec![claims] });
        assert_eq!(relay.add_entries(theirs.id(), &body), Err(Refusal::Malformed));
    }
    assert_eq!(relay.fetch_prekeys(&Session { identity: theirs.id(), device: id(4) }, id(2)), Err(Refusal::NotFound));
    assert_eq!(relay.fetch_prekeys(&one, id(2)), Ok(vec![batch]));
}

/// A thief who has a device keeps adding and removing others. The owner can still remove the thief.
#[test]
fn a_thief_cant_fill_the_log() {
    let mut log = two_devices();
    let (mut relay, _, _, _) = with_identity(&log, limits());
    let mut n = 3;
    // As many devices as there can be, so that each removal is as large as it gets.
    while log.devices().filter(|(_, record)| record.active).count() < MAX_DEVICES {
        log = enroll(&log, n, Policy::UNRESTRICTED);
        n += 1;
    }
    let mut full = log.clone();
    assert_eq!(
        full.append(entry(Some(&log), Change::Enroll { device: device(n), policy: Policy::UNRESTRICTED }, &[Some(2), Some(n)])),
        Err(RejectedEntry::TooManyDevices)
    );
    let size = |log: &IdentityLog| encode_log(log.entries()).len();
    let removed = revoke(&log, 3, Some(2));
    let (removal, addition) = (size(&removed) - size(&log), size(&enroll(&removed, n, Policy::UNRESTRICTED)) - size(&removed));
    assert!((removal + addition) * MAX_LOG_ENTRIES / 2 < MAX_LOG_BYTES, "{removal} and {addition}");
    relay.add_entries(log.id(), &entries(&log, 2)).unwrap();
    let removed = revoke(&log, 2, Some(1));
    relay.add_entries(log.id(), &entries(&removed, log.entries().len())).unwrap();

    // The recovery key still gets in when the list is full.
    let back = and(&log, Change::Enroll { device: device(n), policy: Policy::UNRESTRICTED }, &[None, Some(n)]);
    revoke(&back, 2, Some(n));

    // Room for removals that hold more than they should doesn't exist.
    let sealed_secrets = log.readers_without(&id(3)).map(|to| SealedSecret { to, sealed: vec![9; 1202] }).collect();
    let large = entry(Some(&log), Change::Revoke { device: id(3), sealed_secrets }, &[Some(2)]);
    let large = encode_log_entries(&LogEntries { first: log.entries().len() as u64, is_last: true, entries: vec![large] });
    assert_eq!(relay.add_entries(log.id(), &large), Err(Refusal::Malformed));
    // Another identity's log is refused before its signatures are checked.
    assert_eq!(relay.add_entries(log.id(), &entries(&started(40), 0)), Err(Refusal::Malformed));
}
