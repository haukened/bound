//! A relay gives the answers that `test-vectors` says. They're here because this crate reads JSON.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../../bound-relay-core/tests/common/mod.rs"]
mod common;

use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use common::{ADDRESS, NOW, Tested, limits, relay_with};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn cases(format: &str) -> Vec<Value> {
    let path = format!("{}/../../test-vectors/{format}.json", env!("CARGO_MANIFEST_DIR"));
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!((&file["format"], &file["version"]), (&format.into(), &2.into()));
    serde_json::from_value(file["cases"].take()).unwrap()
}
fn text<'a>(case: &'a Value, field: &str) -> &'a str {
    case[field].as_str().unwrap()
}
fn bytes(case: &Value, field: &str) -> Vec<u8> {
    let digits = text(case, field).as_bytes();
    digits.chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
}

/// Does what `bound-relay` does with a request, but at a fixed time.
fn answer(relay: &mut Tested, case: &Value) -> Result<(), Refusal> {
    let (method, path, body) = (text(case, "method"), text(case, "path"), bytes(case, "body"));
    let header = read_header(text(case, "value")).unwrap();
    let transfer = path.split('/').nth(3).filter(|id| id.len() == 32);
    let transfer = transfer.map(|id| TransferId(u128::from_str_radix(id, 16).unwrap().to_be_bytes()));
    if text(case, "header") == "Bound-Part" {
        let number = path.rsplit('/').next().unwrap().parse().unwrap();
        let Arrival::Read(ticket) = relay.part_arrives(transfer.unwrap(), number, &header, NOW)? else { panic!("here already") };
        assert_eq!(decode_upload_part(&header).unwrap().0.hash, <[u8; 32]>::from(Sha256::digest(&body)));
        return relay.part_saved(&ticket, (number == 0).then_some(&body), NOW).map(drop);
    }
    if text(case, "header") == "Bound-Fetch" {
        let number = path.rsplit('/').next().unwrap().parse().unwrap();
        return relay.fetch(transfer.unwrap(), number, &header, NOW).map(|(_, part)| assert_eq!(part.number, number));
    }
    if path == "/v2/identities" {
        return relay.register(&header, path, &body, NOW).map(drop);
    }
    if let Some((hash, from)) = path.strip_prefix("/v2/recovery/").and_then(|rest| rest.split_once("?from=")) {
        let hash = [&hash[..32], &hash[32..]].map(|half| u128::from_str_radix(half, 16).unwrap().to_be_bytes()).concat();
        return relay.recover(hash.try_into().unwrap(), from.parse().unwrap(), &header, NOW).map(drop);
    }
    if method == "DELETE" && path.starts_with("/v2/identities/") {
        let id = path.rsplit('/').next().unwrap();
        let id = [&id[..32], &id[32..]].map(|half| u128::from_str_radix(half, 16).unwrap().to_be_bytes()).concat();
        return relay.delete_identity(EntryHash(id.try_into().unwrap()), &header, NOW).map(drop);
    }
    let session = relay.check(&header, method, path, &body, NOW)?;
    match path.rsplit('/').next().unwrap() {
        "prekeys" => relay.publish_prekeys(&session, &body),
        "push" => {
            let device = path.split('/').nth(3).unwrap();
            let device = [&device[..32], &device[32..]].map(|half| u128::from_str_radix(half, 16).unwrap().to_be_bytes()).concat();
            let device = DeviceId(device.try_into().unwrap());
            if method == "PUT" {
                relay.save_push_token(&session, device, Service::Apple, &body, NOW)
            } else {
                relay.remove_push_token(&session, device, Service::Apple)
            }
        }
        "claim?for=background" => relay.claim(&session, transfer.unwrap(), true, NOW).map(|until| assert_eq!(until, NOW + 86400)),
        "receipt" => relay.answer(&session, transfer.unwrap(), &body, NOW).map(|outcome| assert_eq!(outcome, Some(Outcome::Delivered))),
        _ => Ok(()),
    }
}

#[test]
fn a_relay_answers_requests_as_the_vectors_say() {
    let mut relay = relay_with(limits()).0;
    relay.turn_on_push(Service::Apple);
    let cases = cases("relay");
    let invite = read_relay_code(text(&cases[0], "setup_code")).unwrap();
    assert_eq!(invite.relay, ADDRESS);
    relay.invite(&invite.code, NOW).unwrap();
    for case in cases {
        let expected = match text(&case, "answer") {
            "ok" => Ok(()),
            "malformed" => Err(Refusal::Malformed),
            "unauthorized" => Err(Refusal::Unauthorized),
            "wrong_time" => Err(Refusal::WrongTime),
            "forbidden" => Err(Refusal::Forbidden),
            "not_found" => Err(Refusal::NotFound),
            "conflict" => Err(Refusal::Conflict),
            "gone" => Err(Refusal::Gone),
            "replayed" => Err(Refusal::Replayed),
            other => panic!("{other}"),
        };
        assert_eq!(answer(&mut relay, &case), expected, "{}", case["name"]);
    }
}

#[test]
fn a_relay_knows_a_drops_key_as_the_vectors_say() {
    let cases = cases("person-relay");
    let new = cases.iter().find(|case| case["name"] == "a new drop").unwrap();
    let drop = DropId(bytes(new, "drop").try_into().unwrap());
    let mut asked = 0;
    for case in &cases {
        // Its own relay for each, as they all have the same nonce.
        let (mut relay, _, session, _) = common::with_identity(&common::two_devices(), limits());
        relay.make_drop(&session, drop, &bytes(new, "bytes")).unwrap();
        let header = |name: &str| read_header(text(case, name)).unwrap();
        match text(case, "what") {
            "request" => {
                let (method, path, body) = (text(case, "method"), text(case, "path"), bytes(case, "body"));
                let answer = relay.check_visitor(&header("Bound-Drop"), method, path, &body, case["time"].as_u64().unwrap());
                let expected = if case["valid"] == true { Ok(Visitor { drop }) } else { Err(Refusal::Unauthorized) };
                assert_eq!(answer, expected, "{}", case["name"]);
            }
            "part" => {
                // The signature is right, but the drop belongs to another identity than the file is for.
                let (part, _) = decode_person_part(&header("Bound-Part")).unwrap();
                let answer = relay.part_arrives(part.preamble.transfer, part.number, &header("Bound-Part"), NOW);
                assert_eq!(answer, Err(Refusal::Forbidden), "{}", case["name"]);
            }
            _ => continue,
        }
        asked += 1;
    }
    assert_eq!(asked, 5);
}

#[test]
fn a_relay_accepts_the_same_logs() {
    for case in cases("identity-log") {
        let log = decode_log(&bytes(&case, "log")).ok().and_then(|entries| IdentityLog::from_entries(entries).ok());
        assert_eq!(log.is_some(), case["valid"].as_bool().unwrap(), "{}", case["name"]);
        if let Some(log) = log {
            assert_eq!((log.id().0.to_vec(), log.head().0.to_vec()), (bytes(&case, "id"), bytes(&case, "head")));
        }
    }
}
