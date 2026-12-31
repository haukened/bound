//! Notes from one person's device to another person's.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::{MAX_NOTE_BYTES, MAX_NOTE_CONTENTS_BYTES, Malformed, decode_note_contents, encode_log, fallback_to_sign, prekeys_to_sign};
use common::*;
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};

/// Ana writes on her phone, with keys 1 to 3. She also has a Mac, with keys 4 to 6. Sam reads on two
/// devices, with keys 11 to 13 and 14 to 16.
const ANA: u8 = 1;
const ANAS_MAC: u8 = 4;
const SAM: u8 = 11;
const SAMS_MAC: u8 = 14;
const NOW: u64 = 1_800_000_000;
const DROP: DropSeed = DropSeed([31; 32]);

fn ana() -> IdentityLog {
    log_of(&[ANA, ANAS_MAC], 0)
}
fn sam() -> IdentityLog {
    log_of(&[SAM, SAMS_MAC], 50)
}
fn number(number: u64) -> Number {
    Number::new(number).unwrap()
}

fn fallback(of: u8, reader: EntryHash) -> SignedFallback {
    let new = NewFallback::new(id(of), reader, NOW, &mut Counting(of)).unwrap();
    new.signed(sign(of, &new.to_sign()))
}
fn contents(log: &IdentityLog) -> NoteContents {
    let mut readers = [id(SAM), id(SAMS_MAC)];
    readers.sort();
    let mut fallbacks = vec![fallback(ANA, sam().id()), fallback(ANAS_MAC, sam().id())];
    fallbacks.sort_by_key(|one| one.fallback.device);
    NoteContents {
        device: id(ANA),
        number: 7,
        time: NOW,
        name: name("Ana"),
        log: log_for_note(log),
        drop: DropAt { relay: Some("https://relay.example".into()), seed: DROP },
        nearby: NumberedKey { number: number(3), key: NearbyKey([32; 32]) },
        prekeys: readers.iter().map(|reader| prekeys(ANA, *reader, 2)).collect(),
        fallbacks,
        seen_log: LogHead { sequence: 1, hash: sam().head() },
        seen_nearby: Some(number(2)),
    }
}
/// Only a few, to keep the examples short.
fn prekeys(of: u8, reader: DeviceId, count: u8) -> SignedPrekeys {
    let keys = (0..count).map(|n| public(40 + n)).collect();
    let batch = bound_wire::UnsignedPrekeys { device: id(of), sender: reader, time: NOW, is_fallback: false, keys };
    SignedPrekeys { signature: sign(of, &prekeys_to_sign(&bound_wire::encode_prekeys(&batch))), batch }
}
fn signed(contents: &[u8], by: u8, writer: EntryHash, reader: EntryHash) -> Vec<u8> {
    encode_signed_note(contents, &sign(by, &note_to_sign(writer, reader, contents)))
}
fn note(contents: &NoteContents) -> Vec<u8> {
    signed(&encode_note_contents(contents), ANA, ana().id(), sam().id())
}

/// What a device's secure hardware would do with each key in turn.
fn note_key(sealed: &SealedNote, drop: DropId, agreement: u8) -> Vec<Vec<u8>> {
    type Kem = DhP256HkdfSha256;
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[agreement; 32]).unwrap();
    let open = |one: &Vec<u8>| {
        let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(&one[..65]).expect("every share looks real");
        let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &share, NOTE_INFO).unwrap();
        receiver.open(&one[65..], &drop.0).ok()
    };
    sealed.keys.iter().filter_map(open).collect()
}

#[test]
fn a_note_says_everything_to_every_device() {
    let (ana, contents) = (ana(), contents(&ana()));
    let signed = note(&contents);
    let drop = DropKey::new(&DROP).unwrap().id().unwrap();
    let sealed = seal_note(&signed, drop, &sam(), &mut rng()).unwrap();
    assert_eq!((sealed.len() as u64) % 4096, 1 + 1 + 1 + 4 * 115 + 3 + 16, "padded");
    let sealed = decode_sealed_note(&sealed).unwrap();
    assert_eq!(sealed.keys.len(), 4);

    let known = Histories::one(ana.first(1).unwrap());
    for device in [SAM, SAMS_MAC] {
        let keys = note_key(&sealed, drop, device + 1);
        assert_eq!(keys.len(), 1);
        let opened = open_note(&sealed, &keys[0]).unwrap();
        assert_eq!(opened, signed);
        let read = read_note(&opened, &known, sam().id()).unwrap();
        assert_eq!((&read.contents, read.log.settled()), (&contents, Some(&ana)));
        assert_eq!(read.prekeys_for(id(device)).unwrap().prekeys, [Prekey(public(40)), Prekey(public(41))]);
        assert_eq!(read.prekeys_for(id(ANA)), None);
    }
    assert!(note_key(&sealed, drop, ANA + 1).is_empty(), "nobody else");
    assert!(note_key(&sealed, DropId([9; 32]), SAM + 1).is_empty(), "left somewhere else");
    let mut altered = sealed.clone();
    altered.ciphertext[0] ^= 1;
    assert_eq!(open_note(&altered, &note_key(&sealed, drop, SAM + 1)[0]), Err(Refused));
    assert_eq!(open_note(&sealed, &[0; 31]), Err(Refused));
}

#[test]
fn a_sealed_note_hides_how_many_devices_there_are() {
    let drop = DropId([1; 32]);
    for (devices, keys) in [(1, 4), (4, 4), (5, 8), (16, 16)] {
        let all: Vec<u8> = (0..devices).map(|n| 11 + 3 * n).collect();
        let mut log = log_of(&all, 0);
        let seal = |log: &IdentityLog| decode_sealed_note(&seal_note(b"note", drop, log, &mut rng()).unwrap()).unwrap();
        let sealed = seal(&log);
        assert_eq!((sealed.keys.len(), sealed.ciphertext.len()), (keys, 4096 + 16));
        if devices > 1 {
            assert_eq!(note_key(&sealed, drop, all[1] + 1).len(), 1);
            remove(&mut log, all[0], all[1]);
            assert!(note_key(&seal(&log), drop, all[1] + 1).is_empty(), "removed");
        }
    }
    // The first key isn't always the same device's.
    let first = (0..64).filter(|_| {
        let mut sealed = decode_sealed_note(&seal_note(b"note", drop, &sam(), &mut rng()).unwrap()).unwrap();
        sealed.keys.truncate(1);
        !note_key(&sealed, drop, SAM + 1).is_empty()
    });
    assert!((2..40).contains(&first.count()));
}

#[test]
fn only_the_writers_active_devices_count() {
    let (ana, sam) = (ana(), sam().id());
    let known = Histories::one(ana.clone());
    let good = contents(&ana);
    let check = |note: &[u8]| read_note(note, &known, sam).map(drop);
    assert_eq!(check(&note(&good)), Ok(()));

    let encoded = encode_note_contents(&good);
    assert_eq!(check(&signed(&encoded, ANAS_MAC, ana.id(), sam)), Err(Refused), "another device's signature");
    assert_eq!(check(&signed(&encoded, ANA, ana.id(), EntryHash([9; 32]))), Err(Refused), "for somebody else");
    assert_eq!(check(&signed(&encoded, ANA, EntryHash([9; 32]), sam)), Err(Refused), "from somebody else");
    assert_eq!(read_note(&note(&good), &known, ana.id()), Err(Refused), "from oneself");
    let stranger = NoteContents { log: log_for_note(&log_of(&[ANA], 7)), ..good.clone() };
    assert_eq!(check(&note(&stranger)), Err(Refused), "another identity's log");
    let forged = NoteContents { prekeys: vec![SignedPrekeys { signature: sign(ANA, b""), ..prekeys(ANA, id(SAM), 1) }], ..good.clone() };
    assert_eq!(check(&note(&forged)), Err(Refused));
    let elsewhere = NoteContents { fallbacks: vec![fallback(ANA, EntryHash([9; 32]))], ..good.clone() };
    assert_eq!(check(&note(&elsewhere)), Err(Refused), "a fallback for somebody else");
    let ahead = NoteContents { nearby: NumberedKey { number: number(1 << 32 | 1), key: NearbyKey([1; 32]) }, ..good.clone() };
    assert_eq!(check(&note(&ahead)), Err(Refused), "a number from after a removal that never was");

    // The note itself brings the news that the Mac is gone.
    let mut newer = ana.clone();
    remove(&mut newer, ANA, ANAS_MAC);
    let read = read_note(&note(&NoteContents { log: log_for_note(&newer), ..good.clone() }), &known, sam).unwrap();
    assert_eq!(read.log.settled(), Some(&newer));
    assert_eq!(read.contents.fallbacks, [fallback(ANA, sam)], "the Mac's fallback doesn't count any more");
    // And the Mac can't write any more, not even with an older log.
    let by_mac = NoteContents { device: id(ANAS_MAC), prekeys: vec![], ..good };
    let by_mac = signed(&encode_note_contents(&by_mac), ANAS_MAC, ana.id(), sam);
    assert_eq!(check(&by_mac), Ok(()));
    assert_eq!(read_note(&by_mac, &read.log, sam), Err(Refused));
}

#[test]
fn a_note_can_bring_a_second_history() {
    let [mut one, mut other] = [ana(), ana()];
    add_device(&mut one, ANA, 21);
    add_device(&mut other, ANAS_MAC, 24);
    let read = read_note(&note(&contents(&one)), &Histories::one(other), sam().id()).unwrap();
    assert!(read.log.disagree());
}

#[test]
fn numbers_make_room_after_a_removal() {
    let mut log = ana();
    let first = Number::next(None, &log).unwrap();
    assert_eq!((first.get(), Number::next(Some(first), &log).unwrap().get()), (1, 2));
    // A stolen device takes the highest one there is.
    let highest = number(u64::from(u32::MAX));
    assert_eq!(Number::next(Some(highest), &log), None);
    assert!(highest.fits(&log) && !number(1 << 32 | 1).fits(&log));
    remove(&mut log, ANA, ANAS_MAC);
    let after = Number::next(Some(highest), &log).unwrap();
    assert!(after > highest && after.fits(&log) && Number::next(Some(after), &log).unwrap() > after);
    // Who knew more before still does.
    assert!(Number::next(Some(number(6)), &log) > Number::next(Some(number(5)), &log));
    assert_eq!((Number::new(0), Number::new(1 << 32)), (None, None));
}

#[test]
fn a_change_of_relay_makes_room_for_nearby_keys() {
    let mut log = ana();
    let next = |previous: Option<Number>, log: &IdentityLog| Number::next_nearby(previous, log).unwrap().get();
    let move_away = |log: &mut IdentityLog| append(log, Change::SetRelay { sealed_relay: None }, &[ANA]);
    assert_eq!((next(None, &log), next(Some(number(1)), &log)), (1, 2));
    move_away(&mut log);
    assert_eq!(Number::first_since_relay(&log).get(), 1 << 16 | 1);
    assert_eq!((next(None, &log), next(Some(number(2)), &log)), (1 << 16 | 1, 1 << 16 | 1));
    assert_eq!(next(Some(number(1 << 16 | 1)), &log), 1 << 16 | 2);
    // A stolen device took a very high one. After its removal, a change of relay still needs a higher number.
    let highest = number(u64::from(u32::MAX));
    remove(&mut log, ANA, ANAS_MAC);
    assert_eq!(next(Some(number(1 << 16 | 5)), &log), 1 << 32 | 1 << 16 | 6);
    let after = Number::next_nearby(Some(highest), &log).unwrap();
    assert!(after > highest && after.fits(&log));
    move_away(&mut log);
    assert!(after < Number::first_since_relay(&log));
}

#[test]
fn a_drops_key_signs_and_names_it() {
    let key = DropKey::new(&DROP).unwrap();
    assert_eq!(key.id(), Ok(DropId::of(&key.public().unwrap())));
    assert!(is_signed_by(&key.public().unwrap(), b"part", &key.sign(b"part").unwrap()));
    assert_ne!(DropKey::new(&new_drop_seed(&mut rng())).unwrap().id(), key.id());
}

#[test]
fn nothing_malformed_is_read_or_panics() {
    let mut good = contents(&ana());
    assert_eq!(decode_note_contents(&encode_note_contents(&good)), Ok(good.clone()));
    let least =
        NoteContents { log: None, drop: DropAt { relay: None, seed: DROP }, prekeys: vec![], fallbacks: vec![], seen_nearby: None, ..good.clone() };
    assert_eq!(decode_note_contents(&encode_note_contents(&least)), Ok(least));
    good.log = Some(vec![]);
    let bytes = encode_note_contents(&good);
    for end in 0..bytes.len() {
        assert!(decode_note_contents(&bytes[..end]).is_err(), "cut at {end}");
    }
    for at in 0..bytes.len() {
        for bit in 0..8 {
            let mut other = bytes.clone();
            other[at] ^= 1 << bit;
            // What can be read has one encoding.
            if let Ok(read) = decode_note_contents(&other) {
                assert_eq!(encode_note_contents(&read), other);
            }
        }
    }
    assert_eq!(decode_note_contents(&vec![0; MAX_NOTE_CONTENTS_BYTES + 1]), Err(Malformed::TooLarge));
    assert_eq!(decode_sealed_note(&vec![0; MAX_NOTE_BYTES + 1]), Err(Malformed::TooLarge));
}

/// The name in a note, as somebody's altered app could write it.
#[test]
fn a_note_with_a_misleading_name_is_refused() {
    let encoded = encode_note_contents(&contents(&ana()));
    let at = encoded.windows(4).position(|bytes| bytes == b"\x63Ana").unwrap();
    let read = |name: &str| {
        let length = u8::try_from(name.len()).unwrap();
        let start = if length < 24 { vec![0x60 | length] } else { vec![0x78, length] };
        let contents = [&encoded[..at], &start, name.as_bytes(), &encoded[at + 4..]].concat();
        read_note(&signed(&contents, ANA, ana().id(), sam().id()), &Histories::one(ana()), sam().id())
    };
    for good in ["Ana", "Ana Lucía 👩‍🔬", &"a".repeat(64)] {
        assert_eq!(read(good).unwrap().contents.name.as_str(), good);
    }
    for bad in ["", " ", " Ana", "Ana\n", "A\u{0}na", "A\u{200b}na", "\u{202e}anA", "A\u{2028}na", &"a".repeat(65)] {
        assert_eq!(read(bad), Err(Refused), "{bad:?}");
    }
}

#[test]
fn the_largest_note_fits() {
    let all: Vec<u8> = (0..16).map(|n| 11 + 3 * n).collect();
    let largest = signed(&vec![0; MAX_NOTE_CONTENTS_BYTES], ANA, ana().id(), sam().id());
    assert!(largest.len() <= 1024 * 1024);
    let sealed = seal_note(&largest, DropId([1; 32]), &log_of(&all, 0), &mut Counting(0)).unwrap();
    // 32 devices can be there after a recovery.
    assert!(sealed.len() + 16 * 115 <= MAX_NOTE_BYTES, "{}", sealed.len());
}

/// The file other implementations test against.
#[test]
fn shared_vectors_match() {
    let (ana, sam) = (ana(), sam());
    let key = DropKey::new(&DROP).unwrap();
    let mut cases = vec![case(
        "drop",
        None,
        &[("drop_seed", quoted(&DROP.0)), ("public_key", quoted(key.public().unwrap().as_bytes())), ("drop", quoted(&key.id().unwrap().0))],
    )];

    let own = fallback(ANA, sam.id());
    let fallback_fields = |one: &SignedFallback| {
        [
            ("device_signing_key", quoted(public(ANA).as_bytes())),
            ("reader", quoted(&one.fallback.reader.0)),
            ("time", one.fallback.time.to_string()),
            ("key", quoted(one.fallback.key.as_bytes())),
            ("signed", quoted(&fallback_to_sign(&one.fallback))),
            ("signature", quoted(&one.signature.0)),
        ]
    };
    cases.push(case("fallback", None, &fallback_fields(&own)));
    let forged = SignedFallback { signature: sign(ANAS_MAC, &fallback_to_sign(&own.fallback)), ..own };
    cases.push(case("fallback signed by another device", Some("BadSignature".into()), &fallback_fields(&forged)));

    let known = ana.first(1).unwrap();
    let mut without_mac = ana.clone();
    remove(&mut without_mac, ANA, ANAS_MAC);
    let whole = contents(&ana);
    let short = NoteContents {
        log: None,
        drop: DropAt { relay: None, seed: DROP },
        prekeys: vec![],
        fallbacks: vec![own],
        seen_nearby: None,
        ..whole.clone()
    };
    let fields = |known: &IdentityLog, note: &[u8]| {
        vec![("known_log", quoted(&encode_log(known.entries()))), ("reader", quoted(&sam.id().0)), ("note", quoted(note))]
    };
    for (name, known, contents) in [("note", &known, &whole), ("note without a relay, log or prekeys", &ana, &short)] {
        let read = read_note(&note(contents), &Histories::one(known.clone()), sam.id()).unwrap();
        assert_eq!((&read.contents, read.log.settled()), (contents, Some(&ana)));
        let mut all = fields(known, &note(contents));
        all.extend([
            ("device", quoted(&contents.device.0)),
            ("number", contents.number.to_string()),
            ("time", contents.time.to_string()),
            ("person_name", format!("\"{}\"", contents.name.as_str())),
            ("log_head", quoted(&ana.head().0)),
            ("relay", contents.drop.relay.as_ref().map_or("null".into(), |relay| format!("\"{relay}\""))),
            ("drop_seed", quoted(&contents.drop.seed.0)),
            ("nearby_number", contents.nearby.number.get().to_string()),
            ("nearby_key", quoted(&contents.nearby.key.0)),
            ("prekeys_for", list(contents.prekeys.iter().map(|one| quoted(&one.batch.sender.0)))),
            ("fallbacks_of", list(contents.fallbacks.iter().map(|one| quoted(&one.fallback.device.0)))),
            ("seen_log", format!("[{}, {}]", contents.seen_log.sequence, quoted(&contents.seen_log.hash.0))),
            ("seen_nearby", contents.seen_nearby.map_or(0, Number::get).to_string()),
        ]);
        cases.push(case(name, None, &all));
    }

    let encoded = encode_note_contents(&short);
    let by_ana = |contents: &[u8]| signed(contents, ANA, ana.id(), sam.id());
    let good = by_ana(&encoded);
    let edit = |change: &dyn Fn(&mut NoteContents)| {
        let mut note = whole.clone();
        change(&mut note);
        by_ana(&encode_note_contents(&note))
    };
    for (name, known, bytes) in [
        ("newer version", &ana, by_ana(&changed(&encoded, 1, 1, 2))),
        ("last byte missing", &ana, good[..good.len() - 1].to_vec()),
        ("a byte too many", &ana, [&good[..], &[0]].concat()),
        ("a byte too many in the contents", &ana, by_ana(&[&encoded[..], &[0]].concat())),
        ("another encoding of the same", &ana, by_ana(&[&[0x98, 11], &encoded[1..]].concat())),
        ("signed by another device", &ana, signed(&encoded, ANAS_MAC, ana.id(), sam.id())),
        ("for another reader", &ana, signed(&encoded, ANA, ana.id(), EntryHash([9; 32]))),
        ("from a device that was removed", &without_mac, {
            signed(&encode_note_contents(&NoteContents { device: id(ANAS_MAC), ..short.clone() }), ANAS_MAC, ana.id(), sam.id())
        }),
        ("another person's log", &ana, edit(&|note| note.log = log_for_note(&sam))),
        ("nearby key's number is 0", &ana, {
            let mut at = encoded.windows(4).position(|bytes| bytes == [0x82, 3, 0x58, 32]).unwrap();
            at += 1;
            by_ana(&changed(&encoded, at, 3, 0))
        }),
        ("number for more removals than there were", &ana, edit(&|note| note.nearby.number = number(1 << 32 | 1))),
        ("relay without HTTPS", &ana, edit(&|note| note.drop.relay = Some("http://relay.example".into()))),
        ("prekeys of another device", &ana, edit(&|note| note.prekeys = vec![prekeys(ANAS_MAC, id(SAM), 1)])),
        ("two batches for one device", &ana, edit(&|note| note.prekeys = vec![prekeys(ANA, id(SAM), 1), prekeys(ANA, id(SAM), 1)])),
        ("batches in the wrong order", &ana, edit(&|note| note.prekeys.reverse())),
        ("prekeys with a wrong signature", &ana, edit(&|note| note.prekeys[0].signature = sign(ANA, b""))),
        ("two fallbacks of one device", &ana, edit(&|note| note.fallbacks = vec![own, own])),
        ("fallback for another person", &ana, edit(&|note| note.fallbacks = vec![fallback(ANA, EntryHash([9; 32]))])),
        ("33 fallbacks", &ana, edit(&|note| note.fallbacks = vec![own; 33])),
    ] {
        assert_eq!(read_note(&bytes, &Histories::one(known.clone()), sam.id()), Err(Refused), "{name}");
        let decoded = bound_wire::decode_signed_note(&bytes).and_then(|(contents, _)| decode_note_contents(contents));
        let reason = decoded.map_or_else(|why| format!("{why:?}"), |_| "Refused".into());
        cases.push(case(name, Some(reason), &fields(known, &bytes)));
    }

    let drop = key.id().unwrap();
    let sealed = seal_note(&good, drop, &sam, &mut Counting(9)).unwrap();
    let sealed_fields = |sealed: &[u8], drop: DropId| {
        vec![
            ("drop", quoted(&drop.0)),
            ("agreement_private_keys", list([quoted(&[SAM + 1; 32]), quoted(&[SAMS_MAC + 1; 32])])),
            ("sealed_note", quoted(sealed)),
        ]
    };
    let open = |sealed: &[u8], drop: DropId| {
        let sealed = decode_sealed_note(sealed).map_err(|why| format!("{why:?}"))?;
        let opened = |device: u8| note_key(&sealed, drop, device + 1).first().and_then(|key| open_note(&sealed, key).ok());
        let (one, other) = (opened(SAM), opened(SAMS_MAC));
        assert_eq!(one, other);
        one.ok_or("Refused".to_string())
    };
    assert_eq!(open(&sealed, drop), Ok(good.clone()));
    let mut all = sealed_fields(&sealed, drop);
    all.push(("note", quoted(&good)));
    cases.push(case("sealed note", None, &all));
    let read = decode_sealed_note(&sealed).unwrap();
    let edit = |change: &dyn Fn(&mut SealedNote)| {
        let mut note = read.clone();
        change(&mut note);
        bound_wire::encode_sealed_note(&note)
    };
    for (name, bytes, drop) in [
        ("sealed note of a newer version", changed(&sealed, 1, 1, 2), drop),
        ("sealed note from another drop", sealed.clone(), DropId([9; 32])),
        ("sealed note for three devices", edit(&|note| note.keys.truncate(3)), drop),
        ("sealed note for nobody", edit(&|note| note.keys.clear()), drop),
        ("sealed note for 36 devices", edit(&|note| note.keys = vec![note.keys[0].clone(); 36]), drop),
        ("sealed note with a short key", edit(&|note| note.keys[0].truncate(112)), drop),
        ("sealed note without padding", edit(&|note| note.ciphertext.truncate(4000)), drop),
        ("sealed note that was altered", edit(&|note| note.ciphertext[0] ^= 1), drop),
        ("sealed note with a byte too many", [&sealed[..], &[0]].concat(), drop),
    ] {
        let reason = open(&bytes, drop).expect_err(name);
        cases.push(case(name, Some(reason), &sealed_fields(&bytes, drop)));
    }
    check_vectors("person-note", &cases);
}
