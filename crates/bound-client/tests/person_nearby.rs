//! How two people's devices recognize each other on a network.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use common::*;

const NOW: u64 = 1_800_000_000;
const ANA: EntryHash = EntryHash([1; 32]);
const SAM: EntryHash = EntryHash([2; 32]);
/// The one that Ana made for Sam.
const KEY: NearbyKey = NearbyKey([31; 32]);

fn advertised() -> Advertisement {
    Advertisement::new(&OwnerSecret([9; 32]), NOW, &mut Counting(3)).unwrap()
}
fn keys(count: u8) -> Vec<NearbyKey> {
    (0..count).map(|n| NearbyKey([100 + n; 32])).collect()
}

#[test]
fn a_person_is_recognized_only_with_their_key() {
    let name = advertised();
    let entries = name.tags(ANA, &[&keys(5)[..], &[KEY]].concat(), NOW, &mut rng()).unwrap();
    let find = |name: &str, entries: &[Vec<u8>], people: &[(EntryHash, NearbyKey)], now| recognize_person(name, entries, people, now);
    let people = [(SAM, NearbyKey([32; 32])), (ANA, KEY)];
    assert_eq!(find(&name.0, &entries, &people, NOW), Some(1));
    for (now, found) in
        [(NOW + PERIOD_SECONDS, true), (NOW - PERIOD_SECONDS, true), (NOW + 2 * PERIOD_SECONDS, false), (NOW - 2 * PERIOD_SECONDS, false)]
    {
        assert_eq!(find(&name.0, &entries, &people, now).is_some(), found, "{now}");
    }
    assert_eq!(find(&name.0, &entries, &[(SAM, KEY)], NOW), None, "played back by the reader's own device");
    let other = Advertisement::new(&OwnerSecret([9; 32]), NOW, &mut rng()).unwrap();
    assert_eq!(find(&other.0, &entries, &people, NOW), None, "tags moved to another name");
    for name in ["", "zz", "00", &name.0[2..], "é"] {
        assert_eq!(find(name, &entries, &people, NOW), None);
    }
    for broken in [vec![], vec![Vec::new()], vec![entries[0][1..].to_vec()], vec![entries[0].clone(), vec![0; 9]][1..].to_vec()] {
        assert_eq!(find(&name.0, &broken, &people, NOW), None);
    }
    // More entries than anyone needs aren't looked at.
    let mut many = vec![vec![0; 240]; 4];
    many.push(entries[0].clone());
    assert_eq!(find(&name.0, &many, &people, NOW), None);
}

#[test]
fn the_record_only_tells_how_many_roughly() {
    let name = advertised();
    for (count, entries) in [(0, 1), (1, 1), (30, 1), (31, 2), (120, 4), (150, 4)] {
        let record = name.tags(ANA, &keys(count), NOW, &mut rng()).unwrap();
        assert_eq!(record.len(), entries);
        assert!(record.iter().all(|entry| entry.len() == 240));
        let found = keys(count).into_iter().filter(|key| recognize_person(&name.0, &record, &[(ANA, key.clone())], NOW).is_some());
        // The first ones have room.
        assert_eq!(found.collect::<Vec<_>>(), keys(count.min(120)));
    }
}

fn greeted() -> [Greeting; 2] {
    let mut sides = [Greeting::new(true, &mut Counting(40)), Greeting::new(false, &mut Counting(80))];
    let nonces = [*sides[0].nonce(), *sides[1].nonce()];
    sides[0].receive_nonce(&nonces[1]).unwrap();
    sides[1].receive_nonce(&nonces[0]).unwrap();
    sides
}

#[test]
fn both_sides_prove_the_key() {
    let [connecting, listening] = greeted();
    let all = [NearbyKey([32; 32]), KEY];
    let proof = connecting.person_proof(&KEY).unwrap();
    assert_eq!(listening.check_person(&proof, &all), Some(1));
    assert_eq!(connecting.check_person(&listening.person_proof(&KEY).unwrap(), &all), Some(1));
    assert_eq!(connecting.check_person(&proof, &all), None, "its own, sent back");
    assert_eq!(listening.check_person(&proof[1..], &all), None);
    assert_eq!(listening.check_person(&proof, &all[..1]), None);
    let mut other = Greeting::new(false, &mut Counting(81));
    other.receive_nonce(connecting.nonce()).unwrap();
    assert_eq!(other.check_person(&proof, &all), None, "another connection");
    // Proofs between own devices are different, also if somebody chose the same key.
    let own = connecting.proof(&OwnerSecret([5; 32])).unwrap();
    assert_eq!(listening.check_person(&own, &[NearbyKey(discovery_key(&OwnerSecret([5; 32])).unwrap())]), None);
    assert!(Greeting::new(true, &mut rng()).person_proof(&KEY).is_err(), "before the other side's message");
}

#[test]
fn everything_after_the_proofs_is_in_an_envelope() {
    let [connecting, listening] = greeted();
    let both = || [connecting.person_envelope(&KEY).unwrap(), listening.person_envelope(&KEY).unwrap()];
    let long = vec![7; 200_000];
    for size in [1, 65_537, 300_000] {
        let [mut one, mut other] = both();
        let sent = [one.seal(b"hello").unwrap(), one.seal(&long).unwrap(), one.seal(b"").unwrap()].concat();
        let arrived: Vec<u8> = sent.chunks(size).flat_map(|part| other.open(part).unwrap()).collect();
        assert_eq!(arrived, [b"hello", &long[..]].concat());
        assert_eq!(one.open(&other.seal(b"back").unwrap()).unwrap(), b"back");
    }
    let [mut one, mut other] = both();
    let (first, second) = (one.seal(b"first").unwrap(), one.seal(b"second").unwrap());
    assert!(one.open(&first).is_err(), "its own, sent back");
    assert!(both()[1].open(&second).is_err(), "out of order");
    assert_eq!(other.open(&first).unwrap(), b"first");
    assert!(other.open(&first).is_err(), "twice");
    for n in 0..first.len() {
        let mut changed = first.clone();
        changed[n] ^= 1;
        // A length that's too high waits for more, and then doesn't fit.
        changed.resize(70_000, 0);
        assert!(both()[1].open(&changed).is_err(), "{n}");
    }
    assert!(both()[1].open(&[0, 0]).is_err(), "an empty record");
    // Another key, another connection, and the owner's devices with the same key.
    assert!(listening.person_envelope(&NearbyKey([32; 32])).unwrap().open(&first).is_err());
    let mut next = Greeting::new(false, &mut Counting(81));
    next.receive_nonce(connecting.nonce()).unwrap();
    assert!(next.person_envelope(&KEY).unwrap().open(&first).is_err());
    let secret = OwnerSecret([5; 32]);
    let same = NearbyKey(discovery_key(&secret).unwrap());
    let sent = connecting.envelope(&secret).unwrap().unwrap().seal(b"first").unwrap();
    assert!(listening.person_envelope(&same).unwrap().open(&sent).is_err());
    assert_eq!(listening.envelope(&secret).unwrap().unwrap().open(&sent).unwrap(), b"first");
}

#[test]
fn only_an_older_own_device_goes_without_an_envelope() {
    let mut greeting = Greeting::new(true, &mut rng());
    assert!(greeting.envelope(&OwnerSecret([5; 32])).is_err() && greeting.person_envelope(&KEY).is_err(), "before the other side's message");
    greeting.receive_nonce(&[9; 32]).unwrap();
    assert!(greeting.envelope(&OwnerSecret([5; 32])).unwrap().is_none());
    assert!(greeting.person_envelope(&KEY).is_err());
}

#[test]
fn shared_vectors_match() {
    let name = advertised();
    let mut cases = Vec::new();
    for (title, keys) in [("one person", vec![KEY]), ("31 people", [&keys(30)[..], &[KEY]].concat())] {
        let entries = name.tags(ANA, &keys, NOW, &mut Counting(7)).unwrap();
        for (when, now) in [("", NOW), (", a period later", NOW + PERIOD_SECONDS)] {
            assert_eq!(recognize_person(&name.0, &entries, &[(ANA, KEY)], now), Some(0));
            cases.push(tags_case(&format!("{title}{when}"), None, &name, &entries, ANA, now));
        }
    }
    let entries = name.tags(ANA, &[KEY], NOW, &mut Counting(7)).unwrap();
    for (title, reader, now) in [("two periods later", ANA, NOW + 2 * PERIOD_SECONDS), ("made by somebody else", SAM, NOW)] {
        assert_eq!(recognize_person(&name.0, &entries, &[(reader, KEY)], now), None);
        cases.push(tags_case(title, Some("NotRecognized".into()), &name, &entries, reader, now));
    }
    let [connecting, listening] = greeted();
    let nonces = |fields: &mut Vec<(&str, String)>| {
        fields.extend([
            ("connecting_nonce", quoted(connecting.nonce())),
            ("listening_nonce", quoted(listening.nonce())),
            ("nearby_key", quoted(&KEY.0)),
        ]);
    };
    let (by_connecting, by_listening) = (connecting.person_proof(&KEY).unwrap(), listening.person_proof(&KEY).unwrap());
    for (title, reason, one, other) in [
        ("both prove the key", None, &by_connecting, &by_listening),
        ("the connecting side's proof sent back", Some("Refused".to_owned()), &by_connecting, &by_connecting),
    ] {
        assert_eq!(connecting.check_person(other, &[KEY]).is_some(), reason.is_none());
        let mut fields = Vec::new();
        nonces(&mut fields);
        fields.extend([("connecting_proof", quoted(one)), ("listening_proof", quoted(other))]);
        if reason.is_none() {
            let [mut one, mut other] = [&connecting, &listening].map(|side| side.person_envelope(&KEY).unwrap());
            for (sent, records) in [("connecting_sends", &mut one), ("listening_sends", &mut other)] {
                fields.push((sent, list([&b"first"[..], b"second"].map(|plain| quoted(&records.seal(plain).unwrap())))));
            }
        }
        cases.push(case(title, reason, &fields));
    }
    let secret = OwnerSecret([9; 32]);
    let mut fields =
        vec![("connecting_nonce", quoted(connecting.nonce())), ("listening_nonce", quoted(listening.nonce())), ("owner_secret", quoted(&secret.0))];
    fields
        .extend([("connecting_proof", quoted(&connecting.proof(&secret).unwrap())), ("listening_proof", quoted(&listening.proof(&secret).unwrap()))]);
    for (sent, side) in [("connecting_sends", &connecting), ("listening_sends", &listening)] {
        let mut envelope = side.envelope(&secret).unwrap().unwrap();
        fields.push((sent, list([&b"first"[..], b"second"].map(|plain| quoted(&envelope.seal(plain).unwrap())))));
    }
    cases.push(case("two devices of one owner", None, &fields));
    check_vectors("person-nearby", &cases);
}

fn tags_case(title: &str, reason: Option<String>, name: &Advertisement, entries: &[Vec<u8>], advertiser: EntryHash, now: u64) -> String {
    let fields = [
        ("name_on_network", format!("\"{}\"", name.0)),
        ("txt", list(entries.iter().map(|entry| quoted(entry)))),
        ("advertiser", quoted(&advertiser.0)),
        ("nearby_key", quoted(&KEY.0)),
        ("now", now.to_string()),
    ];
    case(title, reason, &fields)
}
