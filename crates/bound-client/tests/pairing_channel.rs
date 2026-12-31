//! Who can open a pairing channel, and what happens when something goes wrong.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::{DeviceCode, Role};
use bound_wire::{read_device_code, read_person_code};
use common::{Counting, at, check_vectors, hex, rng};
use hpke::{
    Deserializable, Kem as _, OpModeR, PskBundle, Serializable,
    aead::AesGcm256,
    kdf::HkdfSha256,
    kem::{DhP256HkdfSha256, MlKem768},
    setup_receiver,
};

const DEVICE: Purpose = Purpose::AddDevice(Role::Existing);

fn shown() -> ShownCode {
    ShownCode::new(DEVICE, &mut rng(), at(0)).unwrap()
}
fn scan(shown: &ShownCode, now: u64) -> DeviceCode {
    read_device_code(&shown.text(vec![], at(now)).unwrap().unwrap()).unwrap()
}
fn join(code: &DeviceCode) -> (Channel, Vec<u8>) {
    join_device(code, &mut rng()).unwrap()
}
fn joined(result: Result<Connected, Refused>) -> Channel {
    match result {
        Ok(Connected::Joined(channel)) => channel,
        _ => panic!("not joined"),
    }
}
fn is_refused(result: Result<Connected, Refused>) -> bool {
    result.is_err()
}
/// Both ends of an open channel: the one that scanned, then the one that showed.
fn pair() -> (Channel, Channel) {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    let shower = joined(shown.receive_first(&first, &mut rng(), at(1)));
    hear(&mut scanner, &shower);
    (scanner, shower)
}
/// The one that scanned receives everything that the other has sent.
fn hear(scanner: &mut Channel, shower: &Channel) -> Vec<Option<Vec<u8>>> {
    shower.sent().iter().map(|frame| scanner.open(frame).unwrap()).collect()
}

#[test]
fn both_ways_work_after_a_scan() {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    let mut shower = joined(shown.receive_first(&first, &mut rng(), at(1)));
    assert_eq!(hear(&mut scanner, &shower), [None]);
    for n in 0..300_u32 {
        let m = n.to_le_bytes();
        let frame = shower.seal(&m).unwrap();
        assert_eq!(scanner.open(&frame), Ok(Some(m.to_vec())));
        let frame = scanner.seal(&m).unwrap();
        assert_eq!(shower.open(&frame), Ok(Some(m.to_vec())));
    }
    assert_eq!(shown.text(vec![], at(2)), Ok(None), "the code disappears");
}

#[test]
fn people_connect_with_their_own_codes() {
    let mut shown = ShownCode::new(Purpose::AddPerson, &mut rng(), at(0)).unwrap();
    let code = read_person_code(&shown.text(vec![], at(0)).unwrap().unwrap()).unwrap();
    let (mut sams, first) = join_person(&code, &mut rng()).unwrap();
    let mut anas = joined(shown.receive_first(&first, &mut rng(), at(1)));
    hear(&mut sams, &anas);
    assert_eq!(anas.open(&sams.seal(b"Sam").unwrap()), Ok(Some(b"Sam".to_vec())));
    assert_eq!(anas.binding(), sams.binding());
}

#[test]
fn a_code_only_opens_what_it_was_made_for() {
    // The same key, secret and session, taken out of one kind of code and put in another.
    let mut existing = shown();
    let code = scan(&existing, 0);
    let as_person = bound_domain::PersonCode { invitation: code.invitation.clone() };
    let (_, first) = join_person(&as_person, &mut rng()).unwrap();
    assert!(is_refused(existing.receive_first(&first, &mut rng(), at(1))));
    let (_, first) = join(&DeviceCode { role: Role::New, ..code.clone() });
    assert!(is_refused(existing.receive_first(&first, &mut rng(), at(1))));
    // The real one still works afterwards.
    joined(existing.receive_first(&join(&code).1, &mut rng(), at(1)));
}

#[test]
fn every_part_of_the_code_matters() {
    let (mut shown, other) = (shown(), shown());
    let (code, theirs) = (scan(&shown, 0), scan(&other, 0));
    for change in 0..3 {
        let mut wrong = code.clone();
        match change {
            0 => wrong.invitation.key = theirs.invitation.key,
            1 => wrong.invitation.secret = theirs.invitation.secret.clone(),
            _ => wrong.invitation.session = theirs.invitation.session,
        }
        assert!(is_refused(shown.receive_first(&join(&wrong).1, &mut rng(), at(1))), "change {change}");
    }
}

#[test]
fn only_the_last_two_secrets_open_it() {
    let mut shown = shown();
    let codes: Vec<_> = (0..3)
        .map(|n| {
            if n > 0 {
                assert_eq!(shown.next_change(), at(5 * n));
                shown.change_secret(&mut rng(), at(5 * n));
            }
            scan(&shown, 5 * n)
        })
        .collect();
    assert!(is_refused(shown.receive_first(&join(&codes[0]).1, &mut rng(), at(11))));
    joined(shown.receive_first(&join(&codes[1]).1, &mut rng(), at(11)));
}

#[test]
fn a_photo_stops_working_even_if_the_screen_freezes() {
    let mut shown = shown();
    let code = scan(&shown, 0);
    assert!(is_refused(shown.receive_first(&join(&code).1, &mut rng(), at(10))));
}

#[test]
fn a_second_device_with_the_code_ends_everything() {
    for later in [1, 200] {
        let mut shown = shown();
        let code = scan(&shown, 0);
        let first = join(&code).1;
        joined(shown.receive_first(&first, &mut rng(), at(1)));
        // Even long after the secret stopped working for connecting.
        assert!(matches!(shown.receive_first(&join(&code).1, &mut rng(), at(later)), Ok(Connected::CodeUsedTwice(_))));
        // The first device can't carry on either.
        assert!(is_refused(shown.receive_first(&first, &mut rng(), at(later))));
        assert_eq!(shown.text(vec![], at(later)), Ok(None));
    }
}

#[test]
fn the_same_device_can_reconnect() {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    let mut shower = joined(shown.receive_first(&first, &mut rng(), at(1)));
    hear(&mut scanner, &shower);
    let one = shower.seal(b"one").unwrap();
    let _lost = shower.seal(b"two").unwrap();
    assert_eq!(scanner.open(&one), Ok(Some(b"one".to_vec())));

    assert!(matches!(shown.receive_first(&first, &mut rng(), at(60)), Ok(Connected::Again)));
    assert_eq!(hear(&mut scanner, &shower), [None, None, Some(b"two".to_vec())]);
}

#[test]
fn sessions_end_after_five_minutes() {
    let mut shown = shown();
    for n in 1..=60 {
        shown.change_secret(&mut rng(), at(5 * n));
    }
    let late = scan(&shown, 299);
    assert_eq!(shown.text(vec![], at(300)), Ok(None));
    assert!(is_refused(shown.receive_first(&join(&late).1, &mut rng(), at(300))));

    let mut shown = self::shown();
    let first = join(&scan(&shown, 0)).1;
    joined(shown.receive_first(&first, &mut rng(), at(1)));
    assert!(is_refused(shown.receive_first(&first, &mut rng(), at(300))), "reconnecting too late");
}

#[test]
fn junk_changes_nothing() {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    for length in 0..first.len() {
        assert!(is_refused(shown.receive_first(&first[..length], &mut rng(), at(1))));
    }
    for at_byte in 0..first.len() {
        let mut changed = first.clone();
        changed[at_byte] ^= 1;
        assert!(is_refused(shown.receive_first(&changed, &mut rng(), at(1))), "byte {at_byte}");
    }
    let mut shower = joined(shown.receive_first(&first, &mut rng(), at(1)));
    // Strangers' messages after that aren't mistaken for a second scan.
    assert!(is_refused(shown.receive_first(b"junk", &mut rng(), at(2))));

    hear(&mut scanner, &shower);
    let frame = shower.seal(b"hello").unwrap();
    for at_byte in 0..frame.len() {
        let mut changed = frame.clone();
        changed[at_byte] ^= 1;
        assert_eq!(scanner.open(&changed), Err(Refused), "byte {at_byte}");
    }
    assert_eq!(scanner.open(&frame[..3]), Err(Refused));
    assert_eq!(scanner.open(&frame), Ok(Some(b"hello".to_vec())));
}

#[test]
fn messages_cannot_be_skipped_or_sent_back() {
    let (mut scanner, mut shower) = pair();
    let (one, two) = (shower.seal(b"one").unwrap(), shower.seal(b"two").unwrap());
    assert_eq!(scanner.open(&two), Err(Refused), "one is missing");
    assert_eq!(shower.open(&one), Err(Refused), "its own message");
    assert_eq!(scanner.open(&one), Ok(Some(b"one".to_vec())));
    assert_eq!(scanner.open(&two), Ok(Some(b"two".to_vec())));
    // Channels from different sessions share nothing.
    assert_eq!(pair().0.open(&one), Err(Refused));
}

#[test]
fn nothing_is_said_before_both_have_the_second_secret() {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    let early = *scanner.binding();
    assert!(!scanner.is_ready());
    assert_eq!(scanner.seal(b"My iPhone"), Err(Refused));
    assert!(scanner.sent().is_empty());

    let mut shower = joined(shown.receive_first(&first, &mut rng(), at(1)));
    assert!(shower.is_ready());
    let (answer, one) = (shower.sent()[0].clone(), shower.seal(b"one").unwrap());
    assert_eq!(scanner.open(&one), Err(Refused), "the answer is missing");
    let mut changed = answer.clone();
    changed[500] ^= 1;
    assert_eq!(scanner.open(&changed), Err(Refused));
    assert!(!scanner.is_ready());
    assert_eq!(scanner.open(&answer), Ok(None));
    assert!(scanner.is_ready());
    assert_eq!(scanner.binding(), shower.binding());
    assert_ne!(*scanner.binding(), early, "all keys are new");
    // It comes again after reconnecting. Anything else with its number doesn't belong here.
    assert_eq!(scanner.open(&answer), Ok(None));
    assert_eq!(scanner.open(&changed), Err(Refused));
    assert_eq!(scanner.open(&one), Ok(Some(b"one".to_vec())));
}

#[test]
fn a_first_message_with_a_bad_key_changes_nothing() {
    // Encrypted by somebody who saw the code, but not a key.
    let mut shown = ShownCode::new(DEVICE, &mut Counting(0), at(0)).unwrap();
    let code = scan(&shown, 0);
    let mode = hpke::OpModeS::Psk(PskBundle::new(&code.invitation.secret.0, b"bound/v2/pairing/qr").unwrap());
    let key = <DhP256HkdfSha256 as hpke::Kem>::PublicKey::from_bytes(&code.invitation.key.to_uncompressed()).unwrap();
    let info = [b"bound/v2/pairing/device/existing", code.invitation.session.0.as_slice()].concat();
    let first = |plain: &[u8]| {
        let (share, mut context) = hpke::setup_sender_with_rng::<AesGcm256, HkdfSha256, DhP256HkdfSha256>(&mode, &key, &info, &mut rng()).unwrap();
        [share.to_bytes().as_slice(), &context.seal(plain, &[]).unwrap()].concat()
    };
    for bad in [&[][..], &[0; 1183], &[0xff; 1184], &[0; 1185]] {
        assert!(is_refused(shown.receive_first(&first(bad), &mut rng(), at(1))));
    }
    joined(shown.receive_first(&first(&[0; 1184]), &mut rng(), at(1)));
}

/// Opens the first message to see which ML-KEM key is in it, and finds the private half.
fn key_in(first: &[u8], code: &str, private_key: &<DhP256HkdfSha256 as hpke::Kem>::PrivateKey) -> Vec<u8> {
    let (invitation, label) = match read_device_code(code) {
        Ok(DeviceCode { role: Role::Existing, invitation }) => (invitation, "device/existing"),
        Ok(DeviceCode { role: Role::New, invitation }) => (invitation, "device/new"),
        Err(_) => (read_person_code(code).unwrap().invitation, "person"),
    };
    let info = [format!("bound/v2/pairing/{label}").as_bytes(), &invitation.session.0].concat();
    let mode = OpModeR::Psk(PskBundle::new(&invitation.secret.0, b"bound/v2/pairing/qr").unwrap());
    let share = <DhP256HkdfSha256 as hpke::Kem>::EncappedKey::from_bytes(&first[..65]).unwrap();
    let public =
        setup_receiver::<AesGcm256, HkdfSha256, DhP256HkdfSha256>(&mode, private_key, &share, &info).unwrap().open(&first[65..], &[]).unwrap();
    let pairs = (0..=255).map(|n| MlKem768::gen_keypair_with_rng(&mut Counting(n)));
    pairs.into_iter().find(|(_, key)| key.to_bytes().as_slice() == public).unwrap().0.to_bytes().to_vec()
}

/// The file other implementations test against. If the format changes on purpose, run the tests with
/// BOUND_WRITE_VECTORS=1 to write it again.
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
            let mut shown = ShownCode::new(*purpose, &mut Counting(0), at(0)).unwrap();
            let code = shown.text(vec![], at(0)).unwrap().unwrap();
            // The library makes a key from random bytes this way.
            let private_key = DhP256HkdfSha256::derive_keypair(&(0..32).collect::<Vec<u8>>()).0;
            let (mut joining, first) = match purpose {
                Purpose::AddPerson => join_person(&read_person_code(&code).unwrap(), &mut Counting(100)),
                Purpose::AddDevice(_) => join_device(&read_device_code(&code).unwrap(), &mut Counting(100)),
            }
            .unwrap();
            let mut showing = joined(shown.receive_first(&first, &mut Counting(50), at(0)));
            let answer = showing.sent()[0].clone();
            hear(&mut joining, &showing);
            assert_eq!(showing.binding(), joining.binding());
            let ml_kem_key = key_in(&first, &code, &private_key);
            let binding = if *purpose == Purpose::AddPerson { format!(",\n     \"binding\": \"{}\"", hex(joining.binding())) } else { String::new() };
            let from_showing: Vec<_> = [&b"one"[..], b"two"].map(|m| hex(&showing.seal(m).unwrap())).into();
            let from_joining: Vec<_> = [&b"three"[..], b"four"].map(|m| hex(&joining.seal(m).unwrap())).into();
            format!(
                "    {{\"name\": \"{name}\",\n     \"code\": \"{code}\",\n     \"private_key\": \"{}\",\n     \"ml_kem_private_key\": \"{}\",\n     \"first_message\": \"{}\",\n     \"answer\": \"{}\",\n     \"showing_says\": [\"{}\", \"{}\"], \"showing_sends\": [\"{}\"],\n     \"joining_says\": [\"{}\", \"{}\"], \"joining_sends\": [\"{}\"]{binding}}}",
                hex(&private_key.to_bytes()), hex(&ml_kem_key), hex(&first), hex(&answer),
                hex(b"one"), hex(b"two"), from_showing.join("\", \""),
                hex(b"three"), hex(b"four"), from_joining.join("\", \""),
            )
        })
        .collect();
    check_vectors("pairing-channel", &cases);
}
