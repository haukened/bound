//! Who can open a pairing channel, and what happens when something goes wrong.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use core::time::Duration;

use bound_client::*;
use bound_domain::{DeviceCode, Role};
use bound_wire::{read_device_code, read_person_code};
use hpke::{Kem as _, Serializable, kem::DhP256HkdfSha256};
use rand_core::UnwrapErr;


const DEVICE: Purpose = Purpose::AddDevice(Role::Existing);

fn rng() -> UnwrapErr<getrandom::SysRng> {
    UnwrapErr(getrandom::SysRng)
}
fn at(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}
fn shown() -> ShownCode {
    ShownCode::new(DEVICE, &mut rng(), at(0)).unwrap()
}
fn scan(shown: &ShownCode, now: u64) -> DeviceCode {
    read_device_code(&shown.text(vec![], at(now)).unwrap().unwrap()).unwrap()
}
fn join(code: &DeviceCode) -> (Channel, Vec<u8>) {
    join_device(code, b"My iPhone", &mut rng()).unwrap()
}
fn joined(result: Result<Connected, Refused>) -> (Channel, Vec<u8>) {
    match result {
        Ok(Connected::Joined { channel, hello }) => (channel, hello),
        _ => panic!("not joined"),
    }
}
fn is_refused(result: Result<Connected, Refused>) -> bool {
    result.is_err()
}
/// Both ends of an open channel: the one that scanned, then the one that showed.
fn pair() -> (Channel, Channel) {
    let mut shown = shown();
    let (scanner, first) = join(&scan(&shown, 0));
    (scanner, joined(shown.receive_first(&first, at(1))).0)
}

#[test]
fn both_ways_work_after_a_scan() {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    let (mut shower, hello) = joined(shown.receive_first(&first, at(1)));
    assert_eq!(hello, b"My iPhone");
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
    let (_, first) = join_person(&code, b"Sam", &mut rng()).unwrap();
    assert_eq!(joined(shown.receive_first(&first, at(1))).1, b"Sam");
}

#[test]
fn a_code_only_opens_what_it_was_made_for() {
    // The same key, secret and session, taken out of one kind of code and put in another.
    let mut existing = shown();
    let code = scan(&existing, 0);
    let as_person = bound_domain::PersonCode { invitation: code.invitation.clone() };
    let (_, first) = join_person(&as_person, b"", &mut rng()).unwrap();
    assert!(is_refused(existing.receive_first(&first, at(1))));
    let (_, first) = join(&DeviceCode { role: Role::New, ..code.clone() });
    assert!(is_refused(existing.receive_first(&first, at(1))));
    // The real one still works afterwards.
    joined(existing.receive_first(&join(&code).1, at(1)));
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
        assert!(is_refused(shown.receive_first(&join(&wrong).1, at(1))), "change {change}");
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
    assert!(is_refused(shown.receive_first(&join(&codes[0]).1, at(11))));
    joined(shown.receive_first(&join(&codes[1]).1, at(11)));
}

#[test]
fn a_photo_stops_working_even_if_the_screen_freezes() {
    let mut shown = shown();
    let code = scan(&shown, 0);
    assert!(is_refused(shown.receive_first(&join(&code).1, at(10))));
}

#[test]
fn a_second_device_with_the_code_ends_everything() {
    for later in [1, 200] {
        let mut shown = shown();
        let code = scan(&shown, 0);
        let first = join(&code).1;
        joined(shown.receive_first(&first, at(1)));
        // Even long after the secret stopped working for connecting.
        assert!(matches!(shown.receive_first(&join(&code).1, at(later)), Ok(Connected::CodeUsedTwice)));
        // The first device can't carry on either.
        assert!(is_refused(shown.receive_first(&first, at(later))));
        assert_eq!(shown.text(vec![], at(later)), Ok(None));
    }
}

#[test]
fn the_same_device_can_reconnect() {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    let mut shower = joined(shown.receive_first(&first, at(1))).0;
    let one = shower.seal(b"one").unwrap();
    let _lost = shower.seal(b"two").unwrap();
    assert_eq!(scanner.open(&one), Ok(Some(b"one".to_vec())));

    assert!(matches!(shown.receive_first(&first, at(60)), Ok(Connected::Again)));
    let received: Vec<_> = shower.sent().iter().map(|frame| scanner.open(frame).unwrap()).collect();
    assert_eq!(received, [None, Some(b"two".to_vec())]);
}

#[test]
fn sessions_end_after_five_minutes() {
    let mut shown = shown();
    for n in 1..=60 {
        shown.change_secret(&mut rng(), at(5 * n));
    }
    let late = scan(&shown, 299);
    assert_eq!(shown.text(vec![], at(300)), Ok(None));
    assert!(is_refused(shown.receive_first(&join(&late).1, at(300))));

    let mut shown = self::shown();
    let first = join(&scan(&shown, 0)).1;
    joined(shown.receive_first(&first, at(1)));
    assert!(is_refused(shown.receive_first(&first, at(300))), "reconnecting too late");
}

#[test]
fn junk_changes_nothing() {
    let mut shown = shown();
    let (mut scanner, first) = join(&scan(&shown, 0));
    for length in 0..first.len() {
        assert!(is_refused(shown.receive_first(&first[..length], at(1))));
    }
    for at_byte in 0..first.len() {
        let mut changed = first.clone();
        changed[at_byte] ^= 1;
        assert!(is_refused(shown.receive_first(&changed, at(1))), "byte {at_byte}");
    }
    let mut shower = joined(shown.receive_first(&first, at(1))).0;
    // Strangers' messages after that aren't mistaken for a second scan.
    assert!(is_refused(shown.receive_first(b"junk", at(2))));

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

/// Counts up instead of being random, so the same test always produces the same bytes.
struct Counting(u8);
impl rand_core::TryRng for Counting {
    type Error = core::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        rand_core::utils::next_word_via_fill(self)
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        rand_core::utils::next_word_via_fill(self)
    }
    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), Self::Error> {
        for byte in bytes {
            *byte = self.0;
            self.0 = self.0.wrapping_add(1);
        }
        Ok(())
    }
}
impl rand_core::TryCryptoRng for Counting {}

/// The file other implementations test against. If the format changes on purpose, run the tests with
/// BOUND_WRITE_VECTORS=1 to write it again.
#[test]
fn shared_vectors_match() {
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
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
                Purpose::AddPerson => join_person(&read_person_code(&code).unwrap(), b"hello", &mut Counting(100)),
                Purpose::AddDevice(_) => join_device(&read_device_code(&code).unwrap(), b"hello", &mut Counting(100)),
            }
            .unwrap();
            let mut showing = joined(shown.receive_first(&first, at(0))).0;
            let from_showing: Vec<_> = [&b"one"[..], b"two"].map(|m| hex(&showing.seal(m).unwrap())).into();
            let from_joining: Vec<_> = [&b"three"[..], b"four"].map(|m| hex(&joining.seal(m).unwrap())).into();
            format!(
                "    {{\"name\": \"{name}\",\n     \"code\": \"{code}\",\n     \"private_key\": \"{}\",\n     \"hello\": \"{}\", \"first_message\": \"{}\",\n     \"showing_says\": [\"{}\", \"{}\"], \"showing_sends\": [\"{}\"],\n     \"joining_says\": [\"{}\", \"{}\"], \"joining_sends\": [\"{}\"]}}",
                hex(&private_key.to_bytes()), hex(b"hello"), hex(&first),
                hex(b"one"), hex(b"two"), from_showing.join("\", \""),
                hex(b"three"), hex(b"four"), from_joining.join("\", \""),
            )
        })
        .collect();
    let json = format!("{{\n  \"format\": \"pairing-channel\",\n  \"version\": 1,\n  \"cases\": [\n{}\n  ]\n}}\n", cases.join(",\n"));
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-vectors/pairing-channel.json");
    if std::env::var_os("BOUND_WRITE_VECTORS").is_some() {
        std::fs::write(path, &json).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), json);
}
