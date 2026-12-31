//! What devices and relays say about people.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::*;
use common::*;
use sha2::{Digest, Sha256};

const NOW: u64 = 1_800_000_000;
const RELAY: &str = "https://relay.example";

fn key() -> DropKey {
    DropKey::new(&DropSeed([31; 32]))
}
fn status(notes: u8) -> DropStatus {
    let notes = (0..notes).map(|n| (NoteSlot([n; 16]), u64::from(n) + 5)).collect();
    DropStatus { newest: 90, largest_file: 4 << 30, room_left: 5 << 30, notes, over: 3 }
}
fn inbox() -> Inbox {
    let prekeys = vec![(DeviceId([3; 32]), PrekeysLeft { one_time: 7, fallback: Some(NOW) })];
    Inbox { newest: 8, waiting: vec![TransferId([1; 16])], log: LogHead { sequence: 2, hash: EntryHash([2; 32]) }, prekeys, over: 4 }
}
fn settled(count: u8) -> Vec<Settled> {
    let fate = |n| [Fate::Claimed, Fate::Delivered, Fate::Declined][usize::from(n % 3)];
    (0..count).map(|n| Settled { transfer: TransferId([n; 16]), device: DeviceId([9; 32]), fate: fate(n) }).collect()
}
fn people(notes: u8, count: u8) -> PeopleInbox {
    PeopleInbox { list: Some([6; 32]), notes: (0..notes).map(|n| (DropId([n; 32]), 8)).collect(), settled: settled(count) }
}

/// Reads a header like a relay that knows the drop's key, and says who asks.
fn check(request: &DropRequest, relay: &str, path: &str) -> Option<DropCaller> {
    let (caller, signature) = decode_drop_caller(&read_header(&request.header)?).ok()?;
    let asked = Request { relay, method: request.method, path, body: Sha256::digest(&request.body).into() };
    let public = key().public().unwrap();
    (caller.drop == DropId::of(&public) && is_signed_by(&public, &drop_request_to_sign(&asked, &caller), &signature)).then_some(caller)
}

#[test]
fn a_request_with_a_drops_key_is_for_one_relay_and_path() {
    let path = drop_path(key().id().unwrap());
    let request = DropRequest::new(RELAY, &key(), ("GET", path.clone(), Vec::new()), NOW, &mut rng()).unwrap();
    assert_eq!(check(&request, RELAY, &path).unwrap().time, NOW);
    assert!(check(&request, "https://other.example", &path).is_none() && check(&request, RELAY, &format!("{path}?after=1")).is_none());
    let other = DropKey::new(&DropSeed([32; 32]));
    assert!(check(&DropRequest::new(RELAY, &other, ("GET", path.clone(), Vec::new()), NOW, &mut rng()).unwrap(), RELAY, &path).is_none());
    // One device's header can't be used as a drop's, or the other way round.
    assert!(decode_caller(&read_header(&request.header).unwrap()).is_err());
}

#[test]
fn every_limit_holds() {
    assert!(decode_drop_status(&encode_drop_status(&status(32))).is_ok());
    assert_eq!(decode_drop_status(&encode_drop_status(&status(33))), Err(Malformed::TooLarge));
    let drops = |count: u16| (0..count).map(|n| (DropId(core::array::from_fn(|at| if at < 2 { n.to_be_bytes()[at] } else { 0 })), 1)).collect();
    let inbox_with = |count| encode_people_inbox(&inbox(), &PeopleInbox { notes: drops(count), ..people(0, 100) });
    assert!(decode_people_inbox(&inbox_with(1250)).is_ok());
    assert_eq!(decode_people_inbox(&inbox_with(1251)), Err(Malformed::TooLarge));
    assert_eq!(decode_people_inbox(&encode_people_inbox(&inbox(), &people(1, 101))), Err(Malformed::TooLarge));
    assert!(decode_settled(&encode_settled(&settled(100))).is_ok());
    assert_eq!(decode_settled(&encode_settled(&settled(101))), Err(Malformed::TooLarge));

    let update = |length| encode_people_update(&PeopleUpdate { previous: Some([1; 32]), list: vec![1; length] });
    assert!(decode_people_update(&update(MAX_PEOPLE_BYTES)).is_ok());
    assert_eq!(decode_people_update(&update(MAX_PEOPLE_BYTES + 1)), Err(Malformed::TooLarge));
    assert_eq!(decode_people_update(&update(MAX_PEOPLE_BYTES + 100)), Err(Malformed::TooLarge));
    assert_eq!(decode_people_answer(&encode_people_answer(Some(&vec![1; MAX_PEOPLE_BYTES + 1]))), Err(Malformed::TooLarge));

    let run = |position, length| decode_people_run(&encode_people_run(&PeopleRun { position, is_last: true, bytes: vec![1; length] })).map(|_| ());
    assert_eq!(run(MAX_PEOPLE_BYTES as u64 - 5, 5), Ok(()));
    assert_eq!((run(MAX_PEOPLE_BYTES as u64 - 5, 6), run(u64::MAX, 1)), (Err(Malformed::TooLarge), Err(Malformed::TooLarge)));
}

/// Tries this message whole, cut short anywhere, and with something behind it.
fn only_whole<T>(good: &[u8], decode: impl Fn(&[u8]) -> Result<T, Malformed>) {
    assert!(decode(good).is_ok());
    assert!((0..good.len()).all(|at| decode(&good[..at]).is_err()));
    assert!(decode(&[good, &[0]].concat()).is_err());
}

fn body(name: &str, what: &str, bytes: &[u8], fields: &[(&str, String)]) -> String {
    case(name, None, &[&[("what", format!("\"{what}\"")), ("bytes", quoted(bytes))], fields].concat())
}
fn refused<T: core::fmt::Debug + PartialEq>(
    cases: &mut Vec<String>,
    name: &str,
    what: &str,
    bytes: &[u8],
    result: Result<T, Malformed>,
    why: Malformed,
) {
    assert_eq!(result, Err(why), "{name}");
    cases.push(case(name, Some(format!("{why:?}")), &[("what", format!("\"{what}\"")), ("bytes", quoted(bytes))]));
}
fn fate(fate: Fate) -> &'static str {
    match fate {
        Fate::Claimed => "\"claimed\"",
        Fate::Delivered => "\"delivered\"",
        Fate::Declined => "\"declined\"",
    }
}
fn settled_fields(settled: &[Settled]) -> String {
    let one = |one: &Settled| format!("[{}, {}, {}]", quoted(&one.transfer.0), quoted(&one.device.0), fate(one.fate));
    list(settled.iter().map(one))
}

#[test]
fn relay_vectors_match() {
    let id = key().id().unwrap();
    let mut cases = Vec::new();
    let slot = NoteSlot([5; 16]);
    for (name, method, path, contents) in [
        ("ask about a drop", "GET", format!("{}?after=8&wait=60", drop_path(id)), Vec::new()),
        ("leave a note", "PUT", note_path(id, slot), b"a sealed note".to_vec()),
    ] {
        let request = DropRequest::new(RELAY, &key(), (method, path.clone(), contents.clone()), NOW, &mut Counting(70)).unwrap();
        let (caller, _) = decode_drop_caller(&read_header(&request.header).unwrap()).unwrap();
        let asked = Request { relay: RELAY, method, path: &path, body: Sha256::digest(&contents).into() };
        let fields = [
            ("what", "\"request\"".into()),
            ("relay", format!("\"{RELAY}\"")),
            ("method", format!("\"{method}\"")),
            ("path", format!("\"{path}\"")),
            ("body", quoted(&contents)),
            ("time", NOW.to_string()),
            ("drop_seed", quoted(&[31; 32])),
            ("drop_key", quoted(key().public().unwrap().as_bytes())),
            ("signed", quoted(&drop_request_to_sign(&asked, &caller))),
            ("Bound-Drop", format!("\"{}\"", request.header)),
        ];
        cases.push(case(name, None, &fields));
        assert!(check(&request, RELAY, &path).is_some());
        assert!(check(&request, RELAY, "/v2/people").is_none());
        let mut fields = fields;
        fields[3].1 = "\"/v2/people\"".into();
        cases.push(case(&format!("{name}, but on another path"), Some("Refused".into()), &fields));
    }

    let preamble = Preamble {
        transfer: TransferId([1; 16]),
        sender: Sender::Drop(id),
        recipient: EntryHash([3; 32]),
        expires_at: NOW,
        payload_bytes: 21,
        manifest_bytes: 1040,
        part_bytes: PART_BYTES,
    };
    let part = PartToUpload::new(&Offer { preamble, keys: Vec::new(), manifest: Vec::new() }, 1, 21, [4; 32]).unwrap();
    let header = part.header(&key().sign(&part.to_sign()).unwrap());
    let decoded = read_header(&header).unwrap();
    let (uploaded, signature) = decode_person_part(&decoded).unwrap();
    assert!(is_signed_by(&key().public().unwrap(), &part_to_sign(&uploaded), &signature));
    assert_eq!(decode_upload_part(&decoded).map(|_| ()), Err(Malformed::Invalid));
    let part_fields = [
        ("what", "\"part\"".to_owned()),
        ("path", format!("\"{}\"", part.path())),
        ("drop_key", quoted(key().public().unwrap().as_bytes())),
        ("signed", quoted(&part.to_sign())),
        ("Bound-Part", format!("\"{header}\"")),
    ];
    cases.push(case("part of a file for a person", None, &part_fields));

    let new_drop = encode_new_drop(&key().public().unwrap());
    assert_eq!(decode_new_drop(&new_drop), key().public().map_err(|_| Malformed::Invalid));
    cases.push(body("a new drop", "new drop", &new_drop, &[("drop_key", quoted(key().public().unwrap().as_bytes())), ("drop", quoted(&id.0))]));

    for (name, previous) in [("the first list", None), ("another list", Some([1; 32]))] {
        let bytes = encode_people_update(&PeopleUpdate { previous, list: vec![7; 9] });
        only_whole(&bytes, decode_people_update);
        let previous = previous.map_or("null".into(), |hash| quoted(&hash));
        cases.push(body(name, "people update", &bytes, &[("previous", previous), ("list", quoted(&[7; 9]))]));
    }
    for (name, list) in [("no list yet", None), ("the list", Some(&[7; 9][..]))] {
        let bytes = encode_people_answer(list);
        assert_eq!(decode_people_answer(&bytes), Ok(list.map(<[u8]>::to_vec)));
        cases.push(body(name, "people answer", &bytes, &[("list", list.map_or("null".into(), quoted))]));
    }

    let good_status = encode_drop_status(&status(2));
    assert_eq!(decode_drop_status(&good_status), Ok(status(2)));
    only_whole(&good_status, decode_drop_status);
    let DropStatus { newest, largest_file, room_left, notes, over } = status(2);
    let fields = [
        ("newest", newest.to_string()),
        ("largest_file", largest_file.to_string()),
        ("room_left", room_left.to_string()),
        ("notes", list(notes.iter().map(|(slot, number)| format!("[{}, {number}]", quoted(&slot.0))))),
        ("over", over.to_string()),
    ];
    cases.push(body("a drop with two notes", "drop status", &good_status, &fields));

    let good_inbox = encode_people_inbox(&inbox(), &people(2, 3));
    assert_eq!(decode_people_inbox(&good_inbox), Ok((inbox(), people(2, 3))));
    only_whole(&good_inbox, decode_people_inbox);
    let fields = [
        ("list_hash", quoted(&[6; 32])),
        ("notes", list(people(2, 3).notes.iter().map(|(drop, number)| format!("[{}, {number}]", quoted(&drop.0))))),
        ("settled", settled_fields(&settled(3))),
    ];
    cases.push(body("an inbox with people", "inbox", &good_inbox, &fields));
    let empty = encode_people_inbox(&inbox(), &PeopleInbox::default());
    assert!(decode_people_inbox(&empty).is_ok());
    let fields = [("list_hash", "null".into()), ("notes", "[]".into()), ("settled", "[]".into())];
    cases.push(body("an inbox without people yet", "inbox", &empty, &fields));

    let no_list = encode_people_update(&PeopleUpdate { previous: None, list: Vec::new() });
    refused(&mut cases, "an empty list", "people update", &no_list, decode_people_update(&no_list), Malformed::Invalid);
    let newer = changed(&no_list, 1, 2, 3);
    refused(&mut cases, "a newer version", "people update", &newer, decode_people_update(&newer), Malformed::UnknownVersion);
    let not_a_key = changed(&new_drop, 4, new_drop[4], 5);
    refused(&mut cases, "not a key", "new drop", &not_a_key, decode_new_drop(&not_a_key), Malformed::Invalid);
    let mut backwards = status(2);
    backwards.notes.reverse();
    let backwards = encode_drop_status(&backwards);
    refused(&mut cases, "slots out of order", "drop status", &backwards, decode_drop_status(&backwards), Malformed::Invalid);
    let many = encode_drop_status(&status(33));
    refused(&mut cases, "33 notes", "drop status", &many, decode_drop_status(&many), Malformed::TooLarge);
    let own = encode_inbox(&inbox());
    refused(&mut cases, "an inbox without the sixth field", "inbox", &own, decode_people_inbox(&own), Malformed::Invalid);
    let mut twice = people(1, 0);
    twice.notes.push(twice.notes[0]);
    let twice = encode_people_inbox(&inbox(), &twice);
    refused(&mut cases, "a drop twice", "inbox", &twice, decode_people_inbox(&twice), Malformed::Invalid);
    let last = good_inbox.len() - 1;
    let unknown = changed(&good_inbox, last, 2, 3);
    refused(&mut cases, "an unknown state", "inbox", &unknown, decode_people_inbox(&unknown), Malformed::Invalid);
    assert_eq!(decode_inbox(&good_inbox), Err(Malformed::Invalid), "older apps never get this");
    check_vectors("person-relay", &cases);
}

#[test]
fn lan_vectors_match() {
    let mut cases = Vec::new();
    let taken = encode_taken(TransferId([1; 16]));
    assert_eq!(decode_taken(&taken), Ok(TransferId([1; 16])));
    only_whole(&taken, decode_taken);
    cases.push(body("taken", "12", &taken, &[("transfer", quoted(&[1; 16]))]));

    let note = encode_signed_note(b"contents", &Signature::new(&[2; Signature::BYTES]).unwrap());
    only_whole(&note, |bytes| decode_signed_note(bytes).map(|_| ()));
    cases.push(body("a note", "13", &note, &[("contents", quoted(b"contents")), ("signature", quoted(&[2; 64]))]));

    for (name, position, is_last) in [("the first run of the list", 0, false), ("the last run of the list", 9, true)] {
        let run = PeopleRun { position, is_last, bytes: vec![7; 9] };
        let bytes = encode_people_run(&run);
        assert_eq!(decode_people_run(&bytes), Ok(run));
        only_whole(&bytes, decode_people_run);
        cases.push(body(name, "14", &bytes, &[("position", position.to_string()), ("is_last", is_last.to_string()), ("run", quoted(&[7; 9]))]));
    }

    let good = encode_settled(&settled(3));
    assert_eq!(decode_settled(&good), Ok(settled(3)));
    only_whole(&good, decode_settled);
    cases.push(body("what became of files", "15", &good, &[("settled", settled_fields(&settled(3)))]));

    let short = encode_people_run(&PeopleRun { position: 0, is_last: true, bytes: Vec::new() });
    refused(&mut cases, "an empty run", "14", &short, decode_people_run(&short), Malformed::Invalid);
    let far = encode_people_run(&PeopleRun { position: MAX_PEOPLE_BYTES as u64, is_last: true, bytes: vec![7] });
    refused(&mut cases, "a run past the largest list", "14", &far, decode_people_run(&far), Malformed::TooLarge);
    let cut = &taken[..16];
    refused(&mut cases, "a transfer's ID cut short", "12", cut, decode_taken(cut), Malformed::Invalid);
    let many = encode_settled(&settled(101));
    refused(&mut cases, "101 files", "15", &many, decode_settled(&many), Malformed::TooLarge);
    let unknown = changed(&good, 1 + 1 + 17, 0, 3);
    refused(&mut cases, "an unknown state", "15", &unknown, decode_settled(&unknown), Malformed::Invalid);
    check_vectors("person-lan", &cases);
}
