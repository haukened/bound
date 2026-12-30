//! What two people's devices say while they add each other, and the proof of who they are.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::{
    MAX_ENROLLMENT_BYTES, Malformed, PersonMessage as Message, PersonProof, decode_enrollment, decode_person_message, encode_person_message,
    person_proof_to_sign, read_person_code,
};
use common::*;

/// Ana has a phone, with keys 1 to 3, and shows the code. Sam has one with keys 11 to 13.
const ANA: u8 = 1;
const SAM: u8 = 11;

/// Both ends of a channel for adding a person: Ana's, then Sam's.
fn channel(start: u8) -> (Channel, Channel) {
    let mut shown = ShownCode::new(Purpose::AddPerson, &mut Counting(start), at(0)).unwrap();
    let code = read_person_code(&shown.text(vec![], at(0)).unwrap().unwrap()).unwrap();
    let hello = encode_person_message(&Message::Hello(name("Sam")));
    let (sams, first) = join_person(&code, &hello, &mut Counting(start + 100)).unwrap();
    let Ok(Connected::Joined { channel: anas, hello }) = shown.receive_first(&first, at(1)) else { panic!("not joined") };
    assert_eq!(decode_person_message(&hello), Ok(Message::Hello(name("Sam"))));
    (anas, sams)
}

#[test]
fn each_side_proves_its_identity() {
    let (ana, sam) = (log_of(&[ANA], 0), log_of(&[SAM], 50));
    let (anas, sams) = channel(0);
    let by_ana = sign(ANA, &prove_to_person(&anas, true, (ana.id(), id(ANA)), sam.id()));
    let by_sam = sign(SAM, &prove_to_person(&sams, false, (sam.id(), id(SAM)), ana.id()));
    assert_eq!(check_person(&sams, false, sam.id(), &ana, id(ANA), &by_ana), Ok(()));
    assert_eq!(check_person(&anas, true, ana.id(), &sam, id(SAM), &by_sam), Ok(()));
    // Sent back to whoever made it.
    assert_eq!(check_person(&anas, true, sam.id(), &ana, id(ANA), &by_ana), Err(Refused));
}

#[test]
fn nobody_can_pass_for_somebody_else() {
    let (ana, sam) = (log_of(&[ANA], 0), log_of(&[SAM], 50));
    let (anas, sams) = channel(0);
    let good = sign(SAM, &prove_to_person(&sams, false, (sam.id(), id(SAM)), ana.id()));
    let check = |channel: &Channel, log: &IdentityLog, device, signature| check_person(channel, true, ana.id(), log, device, signature);
    assert_eq!(check(&anas, &sam, id(SAM), &good), Ok(()));

    // Somebody with keys 21 to 23 presents Sam's log.
    let forged = sign(21, &prove_to_person(&sams, false, (sam.id(), id(SAM)), ana.id()));
    assert_eq!(check(&anas, &sam, id(SAM), &forged), Err(Refused));
    assert_eq!(check(&anas, &sam, id(21), &forged), Err(Refused));
    // Sam proved it to somebody in between, who passes it on into another channel.
    assert_eq!(check(&channel(7).0, &sam, id(SAM), &good), Err(Refused));
    // Sam thought it was for somebody else.
    let elsewhere = sign(SAM, &prove_to_person(&sams, false, (sam.id(), id(SAM)), log_of(&[21], 9).id()));
    assert_eq!(check(&anas, &sam, id(SAM), &elsewhere), Err(Refused));
    // The admin key isn't meant for this.
    let admin = sign(SAM + 2, &prove_to_person(&sams, false, (sam.id(), id(SAM)), ana.id()));
    assert_eq!(check(&anas, &sam, id(SAM), &admin), Err(Refused));

    // A device that was removed.
    let mut without = log_of(&[SAM, 14], 50);
    remove(&mut without, SAM, 14);
    let removed = sign(14, &prove_to_person(&sams, false, (without.id(), id(14)), ana.id()));
    assert_eq!(check(&anas, &without, id(14), &removed), Err(Refused));
    // Another own device.
    let own = sign(ANA, &prove_to_person(&sams, false, (ana.id(), id(ANA)), ana.id()));
    assert_eq!(check(&anas, &ana, id(ANA), &own), Err(Refused));
}

fn every_message() -> Vec<(&'static str, Message)> {
    vec![
        ("hello", Message::Hello(name("Zoë"))),
        ("identity", Message::Identity { log: log_of(&[ANA, 4], 0).entries().to_vec(), device: id(ANA) }),
        ("proof", Message::Proof(sign(ANA, b"proof"))),
        ("agreed", Message::Agreed),
        ("note", Message::Note { contents: vec![1, 2, 3], signature: sign(ANA, b"note") }),
        ("done", Message::Done),
        ("declined", Message::Declined),
        ("code used twice", Message::CodeUsedTwice),
    ]
}

fn bad_messages() -> Vec<(&'static str, Vec<u8>)> {
    let identity = encode_person_message(&every_message()[1].1);
    vec![
        ("unknown type", vec![0x81, 8]),
        ("number longer than needed", vec![0x81, 0x18, 3]),
        ("array longer than needed", vec![0x98, 1, 3]),
        ("array without a length", vec![0x9f, 3, 0xff]),
        ("a field too many", vec![0x82, 3, 3]),
        ("name with a line break", vec![0x82, 0, 0x62, b'a', b'\n']),
        ("name that isn't text", vec![0x82, 0, 0x61, 0xff]),
        ("no name", vec![0x82, 0, 0x60]),
        ("name of 65 characters", [&[0x82, 0, 0x78, 65][..], &[b'a'; 65]].concat()),
        ("signature of 63 bytes", [&[0x82, 2, 0x58, 63][..], &[1; 63]].concat()),
        ("text where bytes belong", [&[0x82, 2, 0x78, 64][..], &[b'a'; 64]].concat()),
        ("last byte missing", identity[..identity.len() - 1].to_vec()),
        ("a byte too many", [&identity[..], &[0]].concat()),
        ("nothing", vec![]),
    ]
}

#[test]
fn messages_have_one_form() {
    for (_, message) in every_message() {
        let bytes = encode_person_message(&message);
        assert_eq!(decode_person_message(&bytes), Ok(message.clone()));
        for end in 0..bytes.len() {
            assert!(decode_person_message(&bytes[..end]).is_err(), "{message:?} cut at {end}");
        }
    }
    assert_eq!(decode_person_message(&vec![0; MAX_ENROLLMENT_BYTES + 1]), Err(Malformed::TooLarge));
    // Lengths that aren't there.
    for bad in [&[0x9b, 255, 255, 255, 255, 255, 255, 255, 255, 0][..], &[0x83, 1, 0x5b, 255, 255, 255, 255, 255, 255, 255, 255]] {
        assert!(decode_person_message(bad).is_err());
    }
    // The two kinds differ where it matters.
    let identity = encode_person_message(&every_message()[1].1);
    assert!(decode_enrollment(&identity).is_err());
}

/// The file other implementations test against.
#[test]
fn shared_vectors_match() {
    let message = |bytes: &[u8]| vec![("message", quoted(bytes))];
    let mut cases: Vec<_> = every_message().iter().map(|(name, each)| case(name, None, &message(&encode_person_message(each)))).collect();
    for (name, bytes) in bad_messages() {
        let reason = decode_person_message(&bytes).expect_err(name);
        cases.push(case(name, Some(format!("{reason:?}")), &message(&bytes)));
    }

    // The channel is that of "adding a person" in pairing-channel.json, whoever scanned it.
    let (ana, sam) = (log_of(&[ANA], 0), log_of(&[SAM], 50));
    let mut shown = ShownCode::new(Purpose::AddPerson, &mut Counting(0), at(0)).unwrap();
    let code = read_person_code(&shown.text(vec![], at(0)).unwrap().unwrap()).unwrap();
    let (sams, first) = join_person(&code, b"hello", &mut Counting(100)).unwrap();
    let Ok(Connected::Joined { channel: anas, .. }) = shown.receive_first(&first, at(0)) else { panic!("not joined") };
    let good = PersonProof { binding: *anas.binding(), by_showing: true, showing: ana.id(), joining: sam.id(), device: id(ANA) };
    let other = PersonProof { by_showing: false, device: id(SAM), ..good };
    for (name, proof, signed, by) in [
        ("proof by the side that showed the code", good, good, ANA),
        ("proof by the side that scanned it", other, other, SAM),
        ("proof signed by another device", good, good, SAM),
        ("proof from another channel", good, PersonProof { binding: [9; 32], ..good }, ANA),
        ("proof for the other side", good, PersonProof { by_showing: false, ..good }, ANA),
        ("proof between other people", good, PersonProof { joining: EntryHash([9; 32]), ..good }, ANA),
        ("proof with the identities swapped", good, PersonProof { showing: sam.id(), joining: ana.id(), ..good }, ANA),
    ] {
        let signature = sign(by, &person_proof_to_sign(&signed));
        let checked = if proof.by_showing {
            check_person(&sams, false, sam.id(), &ana, proof.device, &signature)
        } else {
            check_person(&anas, true, ana.id(), &sam, proof.device, &signature)
        };
        let is_valid = proof == signed && public(by) == public(if proof.by_showing { ANA } else { SAM });
        assert_eq!(checked.is_ok(), is_valid, "{name}");
        let key = if proof.by_showing { public(ANA) } else { public(SAM) };
        let fields = [
            ("binding", quoted(&proof.binding)),
            ("side", u8::from(!proof.by_showing).to_string()),
            ("showing_identity", quoted(&proof.showing.0)),
            ("joining_identity", quoted(&proof.joining.0)),
            ("device_signing_key", quoted(key.as_bytes())),
            ("signed", quoted(&person_proof_to_sign(&proof))),
            ("signature", quoted(&signature.0)),
        ];
        cases.push(case(name, (!is_valid).then(|| "BadSignature".into()), &fields));
    }
    check_vectors("person-adding", &cases);
}
