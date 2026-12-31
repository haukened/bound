//! What devices say to a relay.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::num::NonZeroU64;

use bound_domain::*;
use bound_wire::*;

fn preamble(payload: u64, part: u64) -> Preamble {
    Preamble {
        transfer: TransferId([1; 16]),
        sender: DeviceId([2; 32]).into(),
        recipient: EntryHash([3; 32]),
        expires_at: 2_000_000_000,
        payload_bytes: payload,
        manifest_bytes: 1100,
        part_bytes: NonZeroU64::new(part).unwrap(),
    }
}

fn part(number: u64, bytes: u64) -> UploadPart {
    UploadPart { preamble: preamble(250, 100), number, bytes, hash: [4; 32] }
}

#[test]
fn only_parts_that_the_transfer_has_are_accepted() {
    let signature = Signature::new(&[5; Signature::BYTES]).unwrap();
    for (number, bytes, fits) in [
        (0, 1, true),
        (0, 0, false),
        (0, MAX_FIRST_PART_BYTES + 1, false),
        (1, 100, true),
        (1, 99, false),
        (2, 100, true),
        (3, 50, true),
        (3, 100, false),
        (4, 0, false),
        (u64::MAX, 100, false),
    ] {
        let part = part(number, bytes);
        let decoded = decode_upload_part(&encode_upload_part(&part, &signature));
        assert_eq!(decoded, if fits { Ok((part, signature.clone())) } else { Err(Malformed::Invalid) }, "part {number} of {bytes}");
    }
}

#[test]
fn each_field_of_a_request_changes_what_is_signed() {
    let caller = Caller { identity: EntryHash([1; 32]), device: DeviceId([2; 32]), time: 7, nonce: [3; 16] };
    let request = Request { relay: "https://a.example", method: "GET", path: "/v2/inbox", body: [0; 32] };
    let variants = [
        request_to_sign(&request, &caller),
        request_to_sign(&Request { relay: "https://b.example", ..request }, &caller),
        request_to_sign(&Request { method: "PUT", ..request }, &caller),
        // The same letters, split differently.
        request_to_sign(&Request { method: "GET/", path: "v2/inbox", ..request }, &caller),
        request_to_sign(&Request { body: [1; 32], ..request }, &caller),
        request_to_sign(&request, &Caller { identity: EntryHash([9; 32]), ..caller }),
        request_to_sign(&request, &Caller { device: DeviceId([9; 32]), ..caller }),
        request_to_sign(&request, &Caller { time: 8, ..caller }),
        request_to_sign(&request, &Caller { nonce: [9; 16], ..caller }),
    ];
    for (i, a) in variants.iter().enumerate() {
        assert!(variants[i + 1..].iter().all(|b| a != b), "variant {i}");
    }
}

#[test]
fn each_field_of_a_fetch_counts() {
    let fetch = Fetch { identity: EntryHash([1; 32]), device: DeviceId([2; 32]), transfer: TransferId([3; 16]), part: 4, until: 5 };
    let fetches = [
        fetch,
        Fetch { identity: EntryHash([9; 32]), ..fetch },
        Fetch { device: DeviceId([9; 32]), ..fetch },
        Fetch { transfer: TransferId([9; 16]), ..fetch },
        Fetch { part: 5, ..fetch },
        Fetch { until: 6, ..fetch },
    ];
    let mut signed: Vec<_> = fetches.iter().map(|fetch| fetch_to_sign("https://a.example", fetch)).collect();
    signed.push(fetch_to_sign("https://b.example", &fetch));
    for (i, a) in signed.iter().enumerate() {
        assert!(signed[i + 1..].iter().all(|b| a != b), "variant {i}");
    }

    let signature = Signature::new(&[5; Signature::BYTES]).unwrap();
    let bytes = encode_fetch(&fetch, &signature);
    assert_eq!(decode_fetch(&bytes), Ok((fetch, signature.clone())));
    assert_eq!(decode_fetch(&[bytes.clone(), vec![0]].concat()), Err(Malformed::NotCanonical));
    assert_eq!(decode_fetch(&bytes[..bytes.len() - 1]), Err(Malformed::Invalid));
    assert_eq!(decode_fetch(&encode_fetch(&Fetch { part: 0, ..fetch }, &signature)), Err(Malformed::Invalid), "the offer");
    let mut newer = bytes;
    newer[1] = 3;
    assert_eq!(decode_fetch(&newer), Err(Malformed::UnknownVersion));
}

#[test]
fn everything_reads_back_and_has_one_encoding() {
    let signature = Signature::new(&[5; Signature::BYTES]).unwrap();
    let caller = Caller { identity: EntryHash([1; 32]), device: DeviceId([2; 32]), time: 7, nonce: [3; 16] };
    let bytes = encode_caller(&caller, &signature);
    assert_eq!(decode_caller(&bytes), Ok((caller, signature)));
    assert_eq!(decode_caller(&[bytes.clone(), vec![0]].concat()), Err(Malformed::NotCanonical));
    assert_eq!(decode_caller(&bytes[..bytes.len() - 1]), Err(Malformed::Invalid));
    let mut newer = bytes;
    newer[1] = 3;
    assert_eq!(decode_caller(&newer), Err(Malformed::UnknownVersion));

    let invite = Invite { relay: "https://relay.example".into(), code: [6; 16] };
    assert!(decode_invite(&encode_invite(&invite)) == Ok(invite.clone()));
    let plain = Invite { relay: "http://relay.example".into(), ..invite };
    assert!(decode_invite(&encode_invite(&plain)) == Err(Malformed::Invalid));

    let registration = encode_registration(&[6; 16], b"log");
    assert_eq!(decode_registration(&registration), Ok(([6; 16], b"log".as_slice())));

    assert_eq!(encode_push_token(&[7; 3]), [0x82, 2, 0x43, 7, 7, 7]);
    for length in [1, 32, MAX_PUSH_TOKEN_BYTES] {
        assert_eq!(decode_push_token(&encode_push_token(&vec![7; length])), Ok(vec![7; length]));
    }
    for length in [0, MAX_PUSH_TOKEN_BYTES + 1] {
        assert_eq!(decode_push_token(&encode_push_token(&vec![7; length])), Err(Malformed::Invalid));
    }
    assert_eq!(decode_push_token(&[0x82, 2, 0x58, 3, 7, 7, 7]), Err(Malformed::NotCanonical));

    let left = PrekeysLeft { one_time: 100, fallback: None };
    let log = LogHead { sequence: 3, hash: EntryHash([7; 32]) };
    let inbox = Inbox { newest: 9, waiting: vec![TransferId([8; 16])], log, prekeys: vec![(DeviceId([2; 32]), left)], over: 4 };
    let (people, any) = (PeopleInbox::default(), AnyInbox::default());
    assert_eq!(decode_inbox(&encode_inbox(&inbox, &people, &any)), Ok((inbox, people, any)));

    use RelayStatus::*;
    for status in [Uploading(vec![0, 7]), Uploading(vec![]), Stored, Claimed, Expired, Cancelled, Answered(vec![1, 2])] {
        assert_eq!(decode_relay_status(&encode_relay_status(&status)), Ok(status));
    }
    // A list that claims to be endless ends with the bytes.
    assert_eq!(decode_relay_status(&[0x82, 0, 0x9b, 255, 255, 255, 255, 255, 255, 255, 255]), Err(Malformed::Invalid));
}
