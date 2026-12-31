//! Who can open a channel with a typed code, and how many guesses they get.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::{Role, SessionId, TypedCode};
use common::{Counting, at, check_vectors, hex, rng};
use hpke::{Kem as _, Serializable, kem::MlKem768};

const DEVICE: Purpose = Purpose::AddDevice(Role::Existing);

fn shown() -> (ShownDigits, TypedCode) {
    let shown = ShownDigits::new(DEVICE, &[], &mut rng(), at(0)).unwrap();
    let code = shown.code(at(0)).unwrap().clone();
    (shown, code)
}
fn typed(code: &TypedCode, shown: &ShownDigits) -> TypedAttempt {
    TypedAttempt::start(DEVICE, code, shown.session(), &mut rng()).unwrap()
}
fn answer(shown: &mut ShownDigits, share: &[u8]) -> Vec<u8> {
    match shown.receive_share(share, &mut rng(), at(1)) {
        Ok(AfterShare::Answer(answer)) => answer,
        other => panic!("{other:?}"),
    }
}
/// The code with one digit changed.
fn almost(code: &TypedCode, at: usize) -> TypedCode {
    let mut digits = *code.digits();
    digits[at] = if digits[at] == b'9' { b'0' } else { digits[at] + 1 };
    TypedCode::parse(core::str::from_utf8(&digits).unwrap()).unwrap()
}
/// Goes as far as a joined channel at both ends, and returns what was sent on the way.
fn join(shown: &mut ShownDigits, code: &TypedCode) -> (Channel, Channel, Vec<u8>, Vec<u8>) {
    let attempt = typed(code, shown);
    let share = attempt.share().to_vec();
    let (mut typing, proof) = attempt.finish(&answer(shown, &share)).unwrap();
    assert!(typing.seal(b"too early").is_err());
    match shown.receive_proof(&proof, &mut rng(), at(1)) {
        Ok(AfterProof::Joined(showing)) => {
            assert_eq!(typing.open(&showing.sent()[0]), Ok(None));
            (typing, showing, share, proof)
        }
        _ => panic!("not joined"),
    }
}

#[test]
fn the_right_code_opens_a_channel() {
    let (mut shown, code) = shown();
    let (mut typing, mut showing, ..) = join(&mut shown, &code);
    let frame = typing.seal(b"My Mac").unwrap();
    assert_eq!(showing.open(&frame), Ok(Some(b"My Mac".to_vec())));
    let frame = showing.seal(b"My iPhone").unwrap();
    assert_eq!(typing.open(&frame), Ok(Some(b"My iPhone".to_vec())));
    assert_eq!(shown.code(at(1)), None, "the code disappears");
}

#[test]
fn a_code_begins_with_a_number_that_is_free() {
    let new = |in_use: &[u32], seed: u8| ShownDigits::new(DEVICE, in_use, &mut Counting(seed), at(0)).unwrap().code(at(0)).unwrap().clone();
    let begins = |code: &TypedCode| core::str::from_utf8(code.public()).unwrap().parse::<u32>().unwrap();
    let all: Vec<u32> = (0..100).collect();
    for seed in 0..=255 {
        let any = new(&[], seed);
        // In the way of what it would have been. The secret digits stay the same, so they don't depend on it.
        let other = new(&[begins(&any)], seed);
        assert_ne!(other.public(), any.public());
        assert_eq!(other.secret(), any.secret());
        let only = new(&all[1..], seed);
        assert_eq!((only.public(), only.secret()), (&b"00"[..], any.secret()), "one is left");
        assert!(new(&all, seed) == any, "none is left");
    }
    // Every free one comes up, and nothing else.
    let mut seen = [0; 100];
    for _ in 0..2_000 {
        let shown = ShownDigits::new(DEVICE, &all[10..], &mut rng(), at(0)).unwrap();
        seen[begins(shown.code(at(0)).unwrap()) as usize] += 1;
    }
    assert!(seen[..10].iter().all(|times| *times > 100) && seen[10..] == [0; 90], "{seen:?}");
}

#[test]
fn a_wrong_code_is_noticed_and_ends_the_session() {
    for digit in 0..8 {
        let (mut shown, code) = shown();
        let attempt = typed(&almost(&code, digit), &shown);
        let share = attempt.share().to_vec();
        let reply = answer(&mut shown, &share);
        // The typing device notices first.
        assert!(attempt.finish(&reply).is_err(), "digit {digit}");
        // If it answers anyway, or tries the same share again, that was its only guess.
        assert!(matches!(shown.receive_proof(&[0; 32], &mut rng(), at(1)), Ok(AfterProof::WrongCode)));
        assert_eq!(shown.receive_share(&share, &mut rng(), at(1)), Err(Refused));
        assert_eq!(shown.receive_share(typed(&code, &shown).share(), &mut rng(), at(1)), Err(Refused));
        assert_eq!(shown.code(at(1)), None);
    }
}

#[test]
fn codes_only_work_for_their_own_purpose_and_session() {
    let other_purposes = [Purpose::AddDevice(Role::New), Purpose::AddPerson];
    for purpose in other_purposes {
        let (mut shown, code) = shown();
        let attempt = TypedAttempt::start(purpose, &code, shown.session(), &mut rng()).unwrap();
        let reply = answer(&mut shown, attempt.share());
        assert!(attempt.finish(&reply).is_err(), "{purpose:?}");
    }
    let (mut shown, code) = shown();
    let attempt = TypedAttempt::start(DEVICE, &code, SessionId([0; 16]), &mut rng()).unwrap();
    let reply = answer(&mut shown, attempt.share());
    assert!(attempt.finish(&reply).is_err());
}

#[test]
fn two_devices_at_once_end_the_session() {
    let (mut shown, code) = shown();
    let first = typed(&code, &shown);
    answer(&mut shown, first.share());
    assert_eq!(shown.receive_share(typed(&code, &shown).share(), &mut rng(), at(1)), Ok(AfterShare::Ended));
    assert!(shown.receive_proof(&[0; 32], &mut rng(), at(1)).is_err());
}

#[test]
fn the_same_device_can_reconnect() {
    let (mut shown, code) = shown();
    let attempt = typed(&code, &shown);
    let share = attempt.share().to_vec();
    let first = answer(&mut shown, &share);
    assert_eq!(answer(&mut shown, &share), first, "never a second answer to test guesses against");
    let (_, proof) = attempt.finish(&first).unwrap();
    assert!(matches!(shown.receive_proof(&proof, &mut rng(), at(1)), Ok(AfterProof::Joined(_))));

    assert_eq!(answer(&mut shown, &share), first);
    assert!(matches!(shown.receive_proof(&proof, &mut rng(), at(2)), Ok(AfterProof::Again)));
    // Strangers can't disturb it now.
    assert_eq!(shown.receive_share(typed(&code, &shown).share(), &mut rng(), at(2)), Err(Refused));
    assert!(shown.receive_proof(&[0; 32], &mut rng(), at(2)).is_err());
    assert!(matches!(shown.receive_proof(&proof, &mut rng(), at(2)), Ok(AfterProof::Again)));
    assert!(shown.receive_proof(&proof, &mut rng(), at(300)).is_err(), "too late");
}

#[test]
fn a_changed_key_ends_the_session() {
    for at_byte in [32, 36, 600, 1235] {
        let (mut shown, code) = shown();
        let attempt = typed(&code, &shown);
        let reply = answer(&mut shown, attempt.share());
        let (_, mut proof) = attempt.finish(&reply).unwrap();
        assert_eq!(proof.len(), 32 + 4 + 1184 + 16);
        proof[at_byte] ^= 1;
        assert!(matches!(shown.receive_proof(&proof, &mut rng(), at(1)), Ok(AfterProof::WrongCode)));
        proof[at_byte] ^= 1;
        assert!(shown.receive_proof(&proof, &mut rng(), at(1)).is_err());
    }
}

#[test]
fn invalid_shares_do_not_use_up_the_guess() {
    let (mut shown, code) = shown();
    let good = typed(&code, &shown).share().to_vec();
    let mut off_curve = good.clone();
    off_curve[64] ^= 1;
    for bad in [&[][..], &[0], &[0; 65], &good[..64], &off_curve] {
        assert_eq!(shown.receive_share(bad, &mut rng(), at(1)), Err(Refused));
    }
    assert!(shown.receive_proof(&[0; 32], &mut rng(), at(1)).is_err(), "no share yet");
    join(&mut shown, &code);
}

#[test]
fn answers_must_be_whole_and_unchanged() {
    let (mut shown, code) = shown();
    let share = typed(&code, &shown).share().to_vec();
    let reply = answer(&mut shown, &share);
    for bad in [&[][..], &reply[..65], &reply[..96]] {
        assert!(typed(&code, &shown).finish(bad).is_err());
    }
    // An answer meant for someone else.
    assert!(typed(&code, &shown).finish(&reply).is_err());
    // Its own share and nothing more, sent back at it.
    let attempt = typed(&code, &shown);
    let mirrored = [attempt.share(), &[0; 32]].concat();
    assert!(attempt.finish(&mirrored).is_err());
}

#[test]
fn sessions_end_after_five_minutes() {
    let (mut shown, code) = shown();
    assert!(shown.code(at(299)).is_some());
    assert!(shown.code(at(300)).is_none());
    assert_eq!(shown.receive_share(typed(&code, &shown).share(), &mut rng(), at(300)), Err(Refused));
}

/// The file other implementations test against.
#[test]
fn shared_vectors_match() {
    let purposes = [
        ("existing device shows", Purpose::AddDevice(Role::Existing)),
        ("new device shows", Purpose::AddDevice(Role::New)),
        ("adding a person", Purpose::AddPerson),
    ];
    let cases: Vec<_> = purposes
        .iter()
        .map(|(name, purpose)| {
            let mut shown = ShownDigits::new(*purpose, &[], &mut Counting(0), at(0)).unwrap();
            let code = shown.code(at(0)).unwrap().clone();
            // Each side's one-time private key is the next 32 bytes its random source gives.
            let mut random = Counting(100);
            let attempt = TypedAttempt::start(*purpose, &code, shown.session(), &mut random).unwrap();
            // Then comes the ML-KEM key.
            let mut same = Counting(132);
            let ml_kem_key = MlKem768::gen_keypair_with_rng(&mut same).0.to_bytes();
            assert_eq!(random.0, same.0);
            let share = attempt.share().to_vec();
            let Ok(AfterShare::Answer(answer)) = shown.receive_share(&share, &mut Counting(50), at(1)) else { panic!() };
            let (mut typing, proof) = attempt.finish(&answer).unwrap();
            let Ok(AfterProof::Joined(mut showing)) = shown.receive_proof(&proof, &mut Counting(150), at(1)) else { panic!() };
            let sealed_answer = showing.sent()[0].clone();
            assert_eq!(typing.open(&sealed_answer), Ok(None));
            assert_eq!(showing.binding(), typing.binding());
            let binding = if *purpose == Purpose::AddPerson { format!(",\n     \"binding\": \"{}\"", hex(typing.binding())) } else { String::new() };
            let private = |first: u8| hex(&(first..first + 32).collect::<Vec<_>>());
            format!(
                "    {{\"name\": \"{name}\", \"code\": \"{}\", \"session\": \"{}\",\n     \"typing_private_key\": \"{}\", \"showing_private_key\": \"{}\",\n     \"ml_kem_private_key\": \"{}\",\n     \"share\": \"{}\",\n     \"answer\": \"{}\",\n     \"proof\": \"{}\",\n     \"ml_kem_answer\": \"{}\",\n     \"typing_says\": \"{}\", \"typing_sends\": \"{}\",\n     \"showing_says\": \"{}\", \"showing_sends\": \"{}\"{binding}}}",
                core::str::from_utf8(code.digits()).unwrap(), hex(&shown.session().0),
                private(100), private(50), hex(&ml_kem_key), hex(&share), hex(&answer), hex(&proof), hex(&sealed_answer),
                hex(b"one"), hex(&typing.seal(b"one").unwrap()), hex(b"two"), hex(&showing.seal(b"two").unwrap()),
            )
        })
        .collect();
    check_vectors("typed-code", &cases);
}
