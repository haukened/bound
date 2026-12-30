//! Devices of two people on one connection. Who they are and what they say is checked elsewhere.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{sync::Arc, time::Duration};

use bound_client::NewIdentity;
use bound_domain::*;
use bound_lan::{Me, Role, Session, SigningKey, Step};
use p256::ecdsa::{SigningKey as Key, signature::Signer as _};
use rand_core::UnwrapErr;

const ANA: u8 = 1;
const SAM: u8 = 4;
const START: Duration = Duration::from_secs(100);
const SHARED: NearbyKey = NearbyKey([7; 32]);

struct TestKey(Key);
impl SigningKey for TestKey {
    fn public(&self) -> PublicKey {
        PublicKey::from_compressed(self.0.verifying_key().to_sec1_point(true).as_bytes().try_into().unwrap()).unwrap()
    }
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        let signature: p256::ecdsa::Signature = self.0.sign(message);
        Some(Signature(signature.to_bytes().into()))
    }
}
fn key(n: u8) -> TestKey {
    TestKey(Key::from_slice(&[n; 32]).unwrap())
}
fn id(n: u8) -> DeviceId {
    DeviceId::of(&key(n).public())
}
fn rng() -> UnwrapErr<getrandom::SysRng> {
    UnwrapErr(getrandom::SysRng)
}
/// The only device of its owner, whose secret is made of this number.
fn me(first: u8, secret: u8, people: &[NearbyKey]) -> Me {
    let [signing_key, agreement_key, admin_key] = [0, 1, 2].map(|n| key(first + n).public());
    let device = NewDevice { signing_key, agreement_key, admin_key, protection: KeyProtection::Hardware };
    let new = NewIdentity::new(&device, &DeviceName::new("Phone").unwrap(), 100, &mut rng()).unwrap();
    let signature = key(first + 2).sign(new.pending.to_sign()).unwrap();
    let log = new.pending.finish(signature).unwrap();
    Me { id: id(first), log, secrets: vec![OwnerSecret([secret; 32])], people: people.to_vec(), key: Arc::new(key(first)) }
}

/// Passes bytes on, at most `size` at a time, until both sides are quiet. Returns the other steps, and
/// everything that crossed the network.
fn talk(sides: &mut [Session; 2], mut waiting: [Vec<Step>; 2], size: usize) -> ([Vec<Step>; 2], Vec<u8>) {
    let (mut done, mut wire) = ([vec![], vec![]], vec![]);
    while let Some(from) = waiting.iter().position(|steps| !steps.is_empty()) {
        match waiting[from].remove(0) {
            Step::Send(bytes) => {
                for part in bytes.chunks(size) {
                    let more = sides[1 - from].received(part, START);
                    waiting[1 - from].extend(more);
                }
                wire.extend(bytes);
            }
            other => done[from].push(other),
        }
    }
    (done, wire)
}
/// Ana connects to Sam.
fn connect(role: Role, ana: Me, sam: Me, size: usize) -> ([Session; 2], [Vec<Step>; 2], Vec<u8>) {
    let (ana, hello) = Session::new(role, ana, &mut rng(), START);
    let (sam, answer) = Session::new(Role::Listening, sam, &mut rng(), START);
    let mut sides = [ana, sam];
    let (done, wire) = talk(&mut sides, [hello, answer], size);
    (sides, done, wire)
}
fn met() -> [Session; 2] {
    connect(Role::ToPerson(0), me(ANA, 1, &[SHARED]), me(SAM, 2, &[SHARED]), 100_000).0
}

#[test]
fn two_people_meet_and_only_talk_about_files_once_both_are_sure() {
    for size in [1, 100_000] {
        let other = NearbyKey([8; 32]);
        let (ana, sam) = (me(ANA, 1, &[other.clone(), SHARED]), me(SAM, 2, &[SHARED, other]));
        let (mut sides, done, _) = connect(Role::ToPerson(1), ana, sam, size);
        assert_eq!(done, [vec![Step::Met(1)], vec![Step::Met(0)]]);
        assert_eq!(
            sides.each_ref().map(|side| (side.other(), side.is_with_person(), side.is_ready())),
            [(Some(id(SAM)), true, false), (Some(id(ANA)), true, false)]
        );

        let sent = sides[0].introduce(&[vec![1; 9], vec![2]], Some(&[3]));
        let (done, _) = talk(&mut sides, [sent, vec![]], size);
        assert_eq!(done[1], [Step::TheirLog(vec![1; 9]), Step::TheirLog(vec![2]), Step::Note(vec![3])]);

        // Ana is sure and Sam isn't yet, so what Ana says waits.
        let transfer = TransferId([5; 16]);
        assert_eq!(sides[1].cancel(transfer), []);
        assert_eq!(sides[0].trust(), []);
        let sent = sides[0].cancel(transfer);
        assert_eq!(talk(&mut sides, [sent, vec![]], size).0[1], []);
        assert_eq!(sides[1].trust(), [Step::Cancelled(transfer)]);
        let sent = sides[1].taken(transfer);
        assert_eq!(talk(&mut sides, [vec![], sent], size).0[0], [Step::Taken(transfer)]);
    }
}

#[test]
fn a_stranger_sees_no_key() {
    let is_in = |wire: &[u8], n| {
        let public = key(n).0.verifying_key().to_sec1_point(false);
        wire.windows(32).any(|part| part == &public.as_bytes()[1..33])
    };
    for (role, theirs, mine) in [
        (Role::ToPerson(0), vec![NearbyKey([9; 32])], vec![SHARED]),
        (Role::ToPerson(0), vec![SHARED], vec![]),
        // The owner's secret as if it were a nearby key, and a nearby key as if it were the owner's secret.
        (Role::ToPerson(0), vec![NearbyKey([2; 32])], vec![SHARED]),
        (Role::Connecting(0), vec![], vec![NearbyKey([1; 32])]),
    ] {
        let (sides, done, wire) = connect(role, me(ANA, 1, &theirs), me(SAM, 2, &mine), 100_000);
        assert!(done.concat().iter().all(|step| *step == Step::Close), "{done:?}");
        assert!(sides.iter().all(|side| side.other().is_none()));
        assert!(!is_in(&wire, ANA) && !is_in(&wire, SAM));
        // Two nonces and one proof.
        assert_eq!(wire.len(), 3 * (5 + 32));
    }
}

#[test]
fn a_person_and_an_owners_device_never_hear_what_is_for_the_other() {
    // Another device of the owner still gets in where people do.
    let (mut own, done, _) = connect(Role::Connecting(0), me(ANA, 2, &[]), me(SAM, 2, &[SHARED]), 100_000);
    assert!(own.iter().all(|side| !side.is_with_person()));
    // These two have different logs, which no person's device would be asked about.
    assert!(!done.concat().contains(&Step::Met(0)));
    assert_eq!(own[0].introduce(&[vec![1]], Some(&[1])), []);
    assert_eq!(own[0].trust(), []);
    assert_eq!(own[0].taken(TransferId([1; 16])), []);

    let mut sides = met();
    assert_eq!(sides[0].trust(), []);
    assert!(!sides[0].shares_people() && sides[0].send_people(&[1]).is_empty());
    assert_eq!(sides[0].say_prekeys_left(bound_client::PrekeysLeft { one_time: 0, fallback: None }), []);
    // Another log after the note was accepted.
    let sent = sides[1].introduce(&[vec![1]], None);
    assert_eq!(talk(&mut sides, [vec![], sent], 100_000).0[0], [Step::Close]);
}

#[test]
fn a_person_who_does_not_say_who_they_are_is_cut_off() {
    let mut sides = met();
    // Talking doesn't help.
    let later = START + Duration::from_secs(9);
    let sent = sides[0].introduce(&[vec![1]], None);
    let Some(Step::Send(bytes)) = sent.first() else { panic!("{sent:?}") };
    assert_eq!(sides[1].received(bytes, later), [Step::TheirLog(vec![1])]);
    assert_eq!(sides[1].tick(later), []);
    assert_eq!(sides[1].tick(START + Duration::from_secs(10)).last(), Some(&Step::Close));
    // Nor does a log without end.
    let mut sides = met();
    let run = vec![0; 1024 * 1024];
    let sent = sides[0].introduce(&vec![run; 9], None);
    assert_eq!(talk(&mut sides, [sent, vec![]], 100_000).0[1].last(), Some(&Step::Close));
}
