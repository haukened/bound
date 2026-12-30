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
        cases.push(case(title, reason, &fields));
    }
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
