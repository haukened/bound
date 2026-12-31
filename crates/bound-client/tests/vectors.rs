//! The files in `test-vectors` about transfers, receipts, prekeys and relays. Its README explains
//! them. After a deliberate format change, run with BOUND_WRITE_VECTORS=1 to write them again.
//!
//! What's written is what this code does with each case, so a case that's wrongly accepted shows up
//! as a difference too.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::*;
use common::{Counting, check_vectors, device, hex, name, public, sign};
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};
use sha2::{Digest, Sha256};

const PHONE: u8 = 1;
const MAC: u8 = 4;
const PREKEY: PrekeySecret = PrekeySecret([40; 32]);
const NOW: u64 = 1_800_000_000;
const RELAY: &str = "https://relay.example";

fn id(first: u8) -> DeviceId {
    DeviceId::of(&public(first))
}

fn identity() -> NewIdentity {
    NewIdentity::new(&device(PHONE), &name("My iPhone"), 100, &mut Counting(0)).unwrap()
}

/// The phone made this identity and added the Mac.
fn log() -> IdentityLog {
    let pending = identity().pending;
    let signature = sign(PHONE + 2, pending.to_sign());
    let mut log = pending.finish(signature).unwrap();
    let change = Change::Enroll { device: device(MAC).with_sealed_name(vec![1; 40]), policy: Policy::UNRESTRICTED };
    let entry = UnsignedEntry::new(EntryContent { sequence: 1, previous: log.head(), claimed_time: 200, change });
    let signed = |n: u8| Signed { by: Signer::Device(id(n)), signature: sign(n + 2, entry.signed_bytes()) };
    let signatures = vec![signed(PHONE), signed(MAC)];
    log.append(entry.with_signatures(signatures)).unwrap();
    log
}

/// A transfer from the phone to the Mac.
struct Sent {
    key: FileKey,
    manifest: Manifest,
    offer: Offer,
    chunks: Vec<Vec<u8>>,
}

fn send(number: u8, size: u64, file_name: &str, thumbnail: Option<Vec<u8>>) -> Sent {
    let file: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    let key = FileKey([number; 32]);
    let payload = Payload::new(&key, size).unwrap();
    let pieces: Vec<&[u8]> = if size == 0 { vec![&[]] } else { file.chunks(CHUNK_BYTES as usize).collect() };
    let chunks = pieces.iter().zip(0..).map(|(piece, n)| payload.seal(n, piece).unwrap()).collect();
    let manifest = Manifest { name: file_name.into(), media_type: "image/heic".into(), size, hash: sha256(&file), thumbnail };
    let preamble = Preamble {
        transfer: TransferId([number; 16]),
        sender: id(PHONE).into(),
        recipient: log().id(),
        expires_at: NOW + 7 * 86400,
        payload_bytes: encrypted_bytes(size).unwrap(),
        manifest_bytes: sealed_manifest_bytes(&manifest).unwrap(),
        part_bytes: PART_BYTES,
    };
    let offer = offer(&key, preamble, &manifest, PHONE);
    Sent { key, manifest, offer, chunks }
}

fn offer(key: &FileKey, preamble: Preamble, manifest: &Manifest, signed_by: u8) -> Offer {
    let keys = vec![wrap_key(key, &preamble, id(MAC), &public(MAC + 1), &PREKEY.public().unwrap(), &mut Counting(0)).unwrap()];
    let signature = sign(signed_by, &manifest_to_sign(&preamble, &keys, manifest).unwrap());
    Offer { manifest: seal_manifest(key, manifest, &signature).unwrap(), preamble, keys }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// What the Mac's secure hardware would do.
fn open_outer(offer: &Offer) -> Option<Vec<u8>> {
    type Kem = DhP256HkdfSha256;
    let sealed = wrapped_for(offer, id(MAC)).unwrap().1;
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[MAC + 1; 32]).unwrap();
    let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(&sealed[..65]).unwrap();
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &share, WRAPPING_INFO).unwrap();
    receiver.open(&sealed[65..], &wrapping_context(offer)).ok()
}

/// Receives like the Mac. The chunks arrive in this order. Says where it stopped, and why.
fn receive(offer: &[u8], chunks: &[Vec<u8>], order: &[usize]) -> Result<(), String> {
    let offer = decode_offer(offer).map_err(|why| format!("\"refused_at\": \"offer\", \"reason\": \"{why:?}\""))?;
    let at = |step: &str| format!("\"refused_at\": \"{step}\"");
    let inner = open_outer(&offer).ok_or(at("wrapped key"))?;
    unwrap_key(&inner, &offer.preamble, &PREKEY).map_err(|_| at("wrapped key"))?;
    let mut file = Opened::new(&log(), &offer, &inner, &PREKEY).map_err(|_| at("manifest"))?.receive();
    for number in order {
        file.open(&chunks[*number]).map_err(|_| at("chunks"))?;
    }
    if file.is_genuine() { Ok(()) } else { Err(at("chunks")) }
}

#[test]
fn transfers_match() {
    let (small, empty) = (send(1, 5, "Ünï.HEIC", Some(vec![0xff, 0xd8, 0xff])), send(2, 0, "Empty", None));
    let large = send(3, 2 * CHUNK_BYTES + 9, "Photo.heic", None);
    let keys = format!(
        "\"sender_signing_key\": \"{}\",\n     \"agreement_private_key\": \"{}\", \"prekey_private_key\": \"{}\"",
        hex(public(PHONE).as_bytes()),
        hex(&[MAC + 1; 32]),
        hex(&PREKEY.0)
    );
    let mut cases = vec![];
    for (name, sent) in [("small file", &small), ("empty file", &empty), ("three chunks", &large)] {
        let encoded = encode_offer(&sent.offer);
        let order: Vec<_> = (0..sent.chunks.len()).collect();
        assert_eq!(receive(&encoded, &sent.chunks, &order), Ok(()), "{name}");
        let Manifest { name: file_name, media_type, size, hash, thumbnail } = &sent.manifest;
        let thumbnail = thumbnail.as_ref().map_or("null".into(), |picture| format!("\"{}\"", hex(picture)));
        let hashes: Vec<_> = sent.chunks.iter().map(|chunk| format!("\"{}\"", hex(&sha256(chunk)))).collect();
        let payload = if sent.chunks.len() == 1 { format!("\n     \"payload\": \"{}\",", hex(&sent.chunks[0])) } else { String::new() };
        cases.push(format!(
            "    {{\"name\": \"{name}\", \"valid\": true, {keys},\n     \"file_name\": \"{file_name}\", \"media_type\": \"{media_type}\", \"size\": {size}, \"file_hash\": \"{}\", \"thumbnail\": {thumbnail},\n     \"preamble\": \"{}\",\n     \"wrapped_key\": \"{}\",\n     \"inner\": \"{}\", \"file_key\": \"{}\",\n     \"chunk_hashes\": [{}],{payload}\n     \"offer\": \"{}\"}}",
            hex(hash), hex(&encode_preamble(&sent.offer.preamble)), hex(&sent.offer.keys[0].sealed), hex(&open_outer(&sent.offer).unwrap()), hex(&sent.key.0), hashes.join(", "), hex(&encoded)
        ));
    }

    let encoded = encode_offer(&small.offer);
    let changed = |at: usize, from: u8, to: u8| {
        let mut bytes = encoded.clone();
        assert_eq!(bytes[at], from);
        bytes[at] = to;
        bytes
    };
    let mut other_key = small.offer.clone();
    *other_key.keys[0].sealed.last_mut().unwrap() ^= 1;
    let mut short = small.offer.clone();
    short.manifest.pop();
    let Sent { key, manifest, offer: Offer { preamble, .. }, .. } = &small;
    // Whoever may open a transfer knows its file key, and can lock it again for someone else.
    let mut passed_on = small.offer.clone();
    passed_on.preamble.recipient = EntryHash([9; 32]);
    passed_on.keys = offer(key, passed_on.preamble.clone(), manifest, PHONE).keys;
    let lying = |manifest: Manifest| encode_offer(&offer(key, preamble.clone(), &manifest, PHONE));
    let one = &small.chunks;
    let all = encode_offer(&large.offer);
    for (name, offer, chunks, order) in [
        ("newer version", changed(4, 1, 2), one, vec![0]),
        ("unknown suite", changed(5, 1, 2), one, vec![0]),
        ("last byte of the offer missing", encoded[..encoded.len() - 1].to_vec(), one, vec![0]),
        ("manifest shorter than the preamble says", encode_offer(&short), one, vec![0]),
        ("another encoding of the same offer", [&[0x98, 3], &encoded[1..]].concat(), one, vec![0]),
        ("wrapped key altered", encode_offer(&other_key), one, vec![0]),
        ("signed by another device", encode_offer(&offer(key, preamble.clone(), manifest, MAC)), one, vec![0]),
        ("passed on to another identity", encode_offer(&passed_on), one, vec![0]),
        ("size that doesn't fit the payload", lying(Manifest { size: 6, ..manifest.clone() }), one, vec![0]),
        ("hash of another file", lying(Manifest { hash: [9; 32], ..manifest.clone() }), one, vec![0]),
        ("two chunks swapped", all.clone(), &large.chunks, vec![1, 0, 2]),
        ("a chunk twice", all.clone(), &large.chunks, vec![0, 0, 2]),
        ("last chunk missing", all.clone(), &large.chunks, vec![0, 1]),
        ("a chunk left out", all, &large.chunks, vec![0, 2]),
    ] {
        let refused = receive(&offer, chunks, &order).expect_err(name);
        cases.push(format!(
            "    {{\"name\": \"{name}\", \"valid\": false, {refused}, {keys},\n     \"chunks_of\": \"{}\", \"chunks\": {order:?},\n     \"offer\": \"{}\"}}",
            if order == [0] { "small file" } else { "three chunks" }, hex(&offer)
        ));
    }
    cases.extend(person_cases(&small));
    cases.extend(any_cases(&small));
    check_vectors("transfer", &cases);
}

/// Ana's drop for the owner of [`log`], whose phone sends a file to Ana's two devices.
const DROP: DropId = DropId([31; 32]);
const ANA: u8 = 11;
fn ana() -> IdentityLog {
    common::log_of(&[ANA, ANA + 3], 60)
}

struct SentToAna {
    offer: Offer,
    chunk: Vec<u8>,
    file: FileInfo,
}

fn send_to_ana(from: &IdentityLog, by: u8, drop: DropId, signed_by: u8) -> SentToAna {
    let file = FileInfo { name: "Ünï.HEIC".into(), media_type: "image/heic".into(), size: 5, thumbnail: Some(vec![0xff, 0xd8, 0xff]) };
    let prekeys = [ANA, ANA + 3].map(|device| (id(device), PREKEY.public().unwrap())).into();
    let mut sealing = Sealing::for_person(from, id(by), (drop, &ana()), &prekeys, file.clone(), NOW + 7 * 86400, &mut Counting(9)).unwrap();
    let chunk = sealing.seal(&[0, 1, 2, 3, 4]).unwrap();
    let signature = sign(signed_by, &sealing.to_sign().unwrap());
    SentToAna { offer: sealing.finish(&signature).unwrap(), chunk, file }
}

fn open_outer_by(offer: &Offer, device: u8) -> Option<Vec<u8>> {
    type Kem = DhP256HkdfSha256;
    let sealed = wrapped_for(offer, id(device))?.1;
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[device + 1; 32]).unwrap();
    let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(&sealed[..65]).unwrap();
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &share, WRAPPING_INFO).unwrap();
    receiver.open(&sealed[65..], &wrapping_context(offer)).ok()
}

/// Receives like Ana's first device, which gave the drop to the person with this log.
fn receive_as_ana(offer: &[u8], person: &IdentityLog) -> Result<DeviceId, String> {
    let offer = decode_person_offer(offer).map_err(|why| format!("\"refused_at\": \"offer\", \"reason\": \"{why:?}\""))?;
    let at = |step: &str| format!("\"refused_at\": \"{step}\"");
    let inner = open_outer_by(&offer, ANA).ok_or(at("wrapped key"))?;
    unwrap_key(&inner, &offer.preamble, &PREKEY).map_err(|_| at("wrapped key"))?;
    Ok(Opened::from_person((DROP, person), ana().id(), &offer, &inner, &PREKEY).map_err(|_| at("manifest"))?.1)
}

fn person_cases(own: &Sent) -> Vec<String> {
    let sent = send_to_ana(&log(), PHONE, DROP, PHONE);
    let encoded = encode_offer(&sent.offer);
    assert_eq!(receive_as_ana(&encoded, &log()), Ok(id(PHONE)));
    let known = |person: &IdentityLog| {
        format!(
            "\"recipient\": \"{}\", \"drop\": \"{}\",\n     \"sender_log\": \"{}\",\n     \"agreement_private_key\": \"{}\", \"prekey_private_key\": \"{}\"",
            hex(&ana().id().0),
            hex(&DROP.0),
            hex(&encode_log(person.entries())),
            hex(&[ANA + 1; 32]),
            hex(&PREKEY.0)
        )
    };
    let (sealed, inner) = (wrapped_for(&sent.offer, id(ANA)).unwrap().1, open_outer_by(&sent.offer, ANA).unwrap());
    let key = unwrap_key(&inner, &sent.offer.preamble, &PREKEY).unwrap();
    let mut cases = vec![format!(
        "    {{\"name\": \"for a person\", \"valid\": true, {},\n     \"sender_device\": \"{}\", \"file_name\": \"{}\", \"media_type\": \"{}\", \"size\": {}, \"file_hash\": \"{}\", \"thumbnail\": \"{}\",\n     \"preamble\": \"{}\",\n     \"wrapped_key\": \"{}\",\n     \"inner\": \"{}\", \"file_key\": \"{}\",\n     \"chunk_hashes\": [\"{}\"],\n     \"payload\": \"{}\",\n     \"offer\": \"{}\"}}",
        known(&log()),
        hex(&id(PHONE).0),
        sent.file.name,
        sent.file.media_type,
        sent.file.size,
        hex(&sha256(&[0, 1, 2, 3, 4])),
        hex(sent.file.thumbnail.as_ref().unwrap()),
        hex(&encode_preamble(&sent.offer.preamble)),
        hex(sealed),
        hex(&inner),
        hex(&key.0),
        hex(&sha256(&sent.chunk)),
        hex(&sent.chunk),
        hex(&encoded)
    )];

    let kim = common::log_of(&[21], 80);
    let mut without_phone = log();
    common::remove(&mut without_phone, MAC, PHONE);
    let mut other_drop = sent.offer.clone();
    other_drop.preamble.sender = Sender::Drop(DropId([32; 32]));
    // Whoever may open it knows the file key, and can lock it again for somebody else.
    let mut passed_on = sent.offer.clone();
    passed_on.preamble.recipient = EntryHash([9; 32]);
    let lock = |keys: &[WrappedKey], preamble: &Preamble| -> Vec<WrappedKey> {
        let key_of = |device| public(if device == id(ANA) { ANA + 1 } else { ANA + 4 });
        keys.iter()
            .map(|one| wrap_key(&key, preamble, one.device, &key_of(one.device), &PREKEY.public().unwrap(), &mut Counting(9)).unwrap())
            .collect()
    };
    passed_on.keys = lock(&passed_on.keys, &passed_on.preamble);
    other_drop.keys = lock(&other_drop.keys, &other_drop.preamble);
    for (name, offer, person) in [
        ("for a person, but between own devices", encode_offer(&own.offer), log()),
        ("for a person, newer version", common::changed(&encoded, 4, 2, 3), log()),
        ("for a person, signed by another device than it names", encode_offer(&send_to_ana(&log(), PHONE, DROP, MAC).offer), log()),
        ("for a person, from a device that was removed", encoded.clone(), without_phone),
        // Kim sends with her own drop, and says that it's from somebody else.
        ("for a person, from somebody who names another person", encoded.clone(), kim.clone()),
        ("for a person, from somebody who wasn't given this drop", encode_offer(&send_to_ana(&kim, 21, DROP, 21).offer), log()),
        ("for a person, with another drop", encode_offer(&other_drop), log()),
        ("for a person, passed on to another identity", encode_offer(&passed_on), log()),
    ] {
        let refused = receive_as_ana(&offer, &person).expect_err(name);
        cases.push(format!("    {{\"name\": \"{name}\", \"valid\": false, {refused}, {},\n     \"offer\": \"{}\"}}", known(&person), hex(&offer)));
    }
    // And the other way round.
    let refused = receive(&encoded, &[], &[]).expect_err("version 2 between own devices");
    let name = "between own devices, but for a person";
    cases.push(format!(
        "    {{\"name\": \"{name}\", \"valid\": false, {refused}, \"sender_signing_key\": \"{}\",\n     \"offer\": \"{}\"}}",
        hex(public(PHONE).as_bytes()),
        hex(&encoded)
    ));
    cases
}

const TABLET: u8 = 7;
fn log_of_three() -> IdentityLog {
    let mut log = log();
    common::add_device(&mut log, PHONE, TABLET);
    log
}

fn send_to_any(signed_by: u8) -> (Offer, Vec<u8>) {
    let file = FileInfo { name: "Ünï.HEIC".into(), media_type: "image/heic".into(), size: 5, thumbnail: Some(vec![0xff, 0xd8, 0xff]) };
    let prekeys = [MAC, TABLET].map(|device| (id(device), PREKEY.public().unwrap())).into();
    let mut sealing = Sealing::for_any(&log_of_three(), id(PHONE), &prekeys, file, NOW + 7 * 86400, &mut Counting(120)).unwrap();
    let chunk = sealing.seal(&[0, 1, 2, 3, 4]).unwrap();
    let signature = sign(signed_by, &sealing.to_sign().unwrap());
    (sealing.finish(&signature).unwrap(), chunk)
}

/// Receives like one of the owner's devices, where only a file for any of them belongs.
fn receive_as_any(offer: &[u8], device: u8) -> Result<Manifest, String> {
    let offer = decode_offer_for_any(offer).map_err(|why| format!("\"refused_at\": \"offer\", \"reason\": \"{why:?}\""))?;
    open_as(&offer, device)
}

fn open_as(offer: &Offer, device: u8) -> Result<Manifest, String> {
    let at = |step: &str| format!("\"refused_at\": \"{step}\"");
    let inner = open_outer_by(offer, device).ok_or(at("wrapped key"))?;
    unwrap_key(&inner, &offer.preamble, &PREKEY).map_err(|_| at("wrapped key"))?;
    Ok(Opened::new(&log_of_three(), offer, &inner, &PREKEY).map_err(|_| at("manifest"))?.manifest)
}

fn any_cases(own: &Sent) -> Vec<String> {
    let (offer, chunk) = send_to_any(PHONE);
    let encoded = encode_offer(&offer);
    let keys = |device: u8| {
        format!(
            "\"sender_signing_key\": \"{}\",\n     \"agreement_private_key\": \"{}\", \"prekey_private_key\": \"{}\"",
            hex(public(PHONE).as_bytes()),
            hex(&[device + 1; 32]),
            hex(&PREKEY.0)
        )
    };
    let mut cases = vec![];
    let mut key = FileKey([0; 32]);
    for (name, device) in [("for any device, on the first", MAC), ("for any device, on the second", TABLET)] {
        let manifest = receive_as_any(&encoded, device).unwrap();
        let (sealed, inner) = (wrapped_for(&offer, id(device)).unwrap().1, open_outer_by(&offer, device).unwrap());
        key = unwrap_key(&inner, &offer.preamble, &PREKEY).unwrap();
        cases.push(format!(
            "    {{\"name\": \"{name}\", \"valid\": true, {},\n     \"file_name\": \"{}\", \"media_type\": \"{}\", \"size\": {}, \"file_hash\": \"{}\", \"thumbnail\": \"{}\",\n     \"preamble\": \"{}\",\n     \"wrapped_key\": \"{}\",\n     \"inner\": \"{}\", \"file_key\": \"{}\",\n     \"chunk_hashes\": [\"{}\"],\n     \"payload\": \"{}\",\n     \"offer\": \"{}\"}}",
            keys(device),
            manifest.name,
            manifest.media_type,
            manifest.size,
            hex(&manifest.hash),
            hex(manifest.thumbnail.as_ref().unwrap()),
            hex(&encode_preamble(&offer.preamble)),
            hex(sealed),
            hex(&inner),
            hex(&key.0),
            hex(&sha256(&chunk)),
            hex(&chunk),
            hex(&encoded)
        ));
    }

    // Each device that may open it knows the file key, and can lock it again. What it can't do is sign.
    let relabelled = |sender: Sender| {
        let mut other = offer.clone();
        other.preamble.sender = sender;
        for one in &mut other.keys {
            let agreement_key = public(if one.device == id(MAC) { MAC + 1 } else { TABLET + 1 });
            *one = wrap_key(&key, &other.preamble, one.device, &agreement_key, &PREKEY.public().unwrap(), &mut Counting(120)).unwrap();
        }
        other
    };
    let (for_person, as_own) = (encode_offer(&send_to_ana(&log(), PHONE, DROP, PHONE).offer), relabelled(id(PHONE).into()));
    for (name, offer) in [
        ("for any device, but for one", encode_offer(&own.offer)),
        ("for any device, but for a person", for_person),
        ("for any device, newer version", common::changed(&encoded, 4, 3, 4)),
        ("for any device, signed by another device", encode_offer(&send_to_any(MAC).0)),
        ("for any device, sent by another device than the one that signed", encode_offer(&relabelled(Sender::ForAny(id(TABLET))))),
    ] {
        let refused = receive_as_any(&offer, MAC).expect_err(name);
        cases.push(format!("    {{\"name\": \"{name}\", \"valid\": false, {refused}, {},\n     \"offer\": \"{}\"}}", keys(MAC), hex(&offer)));
    }
    // And the other way round: neither as it is, nor with its version changed.
    let name = "for one device, but for any";
    let refused = receive(&encoded, &[], &[]).expect_err(name);
    cases.push(format!("    {{\"name\": \"{name}\", \"valid\": false, {refused}, {},\n     \"offer\": \"{}\"}}", keys(MAC), hex(&encoded)));
    let name = "for one device, but signed for any";
    let refused = open_as(&as_own, MAC).expect_err(name);
    let as_own = encode_offer(&as_own);
    assert!(decode_offer(&as_own).is_ok());
    cases.push(format!("    {{\"name\": \"{name}\", \"valid\": false, {refused}, {},\n     \"offer\": \"{}\"}}", keys(MAC), hex(&as_own)));
    let name = "for a person, but for any device";
    let refused = receive_as_ana(&encoded, &log()).expect_err(name);
    cases.push(format!(
        "    {{\"name\": \"{name}\", \"valid\": false, {refused}, \"recipient\": \"{}\",\n     \"offer\": \"{}\"}}",
        hex(&ana().id().0),
        hex(&encoded)
    ));
    cases
}

#[test]
fn receipts_match() {
    let (log, offer) = (log(), send(1, 5, "Ünï.HEIC", Some(vec![0xff, 0xd8, 0xff])).offer);
    let write = |outcome| write_receipt(&offer, id(MAC), outcome, NOW).0;
    let signed = |receipt: &[u8], by| encode_signed_receipt(receipt, &sign(by, &receipt_to_sign(receipt)));
    let key = hex(public(MAC).as_bytes());
    let about = format!(
        "\"device_signing_key\": \"{key}\", \"transfer\": \"{}\",\n     \"offer_hash\": \"{}\"",
        hex(&offer.preamble.transfer.0),
        hex(&offer_hash(&offer))
    );
    let mut cases = vec![];
    for (name, outcome, result, problem) in [
        ("delivered", Outcome::Delivered, 0, "null"),
        ("declined", Outcome::Declined, 1, "null"),
        ("failed: no key", Outcome::Failed(Problem::CannotOpen), 2, "1"),
        ("failed: damaged", Outcome::Failed(Problem::Damaged), 2, "2"),
        ("failed: disk full", Outcome::Failed(Problem::NoSpace), 2, "3"),
    ] {
        let bytes = signed(&write(outcome), MAC);
        assert_eq!(read_receipt(&log, &offer, &bytes).unwrap().outcome, outcome);
        cases.push(format!(
            "    {{\"name\": \"{name}\", \"valid\": true, {about},\n     \"result\": {result}, \"problem\": {problem}, \"time\": {NOW},\n     \"signed_receipt\": \"{}\"}}",
            hex(&bytes)
        ));
    }

    let delivered = write(Outcome::Delivered);
    // The version comes first. The result and the problem follow two byte strings, of 16 and 32 bytes.
    let changed = |at: usize, from: u8, to: u8| {
        let mut bytes = delivered.clone();
        assert_eq!(bytes[at], from);
        bytes[at] = to;
        bytes
    };
    let good = signed(&delivered, MAC);
    let other = write_receipt(&send(2, 0, "Empty", None).offer, id(MAC), Outcome::Delivered, NOW).0;
    for (name, bytes) in [
        ("newer version", signed(&changed(1, 1, 2), MAC)),
        ("unknown result", signed(&changed(53, 0, 3), MAC)),
        ("delivered with a problem", signed(&changed(54, 0xf6, 1), MAC)),
        ("last byte missing", good[..good.len() - 1].to_vec()),
        ("a byte too many", [&good[..], &[0]].concat()),
        ("signed by the sender", signed(&delivered, PHONE)),
        ("result changed after signing", encode_signed_receipt(&changed(53, 0, 1), &sign(MAC, &receipt_to_sign(&delivered)))),
        ("about another offer", signed(&other, MAC)),
    ] {
        assert_eq!(read_receipt(&log, &offer, &bytes), Err(Refused), "{name}");
        let read = decode_signed_receipt(&bytes).and_then(|(receipt, signature)| Ok((decode_receipt(receipt)?, receipt, signature)));
        let reason = match read {
            Err(why) => format!("{why:?}"),
            Ok((_, receipt, signature)) if !is_signed_by(&public(MAC), &receipt_to_sign(receipt), &signature) => "BadSignature".into(),
            Ok(_) => "OtherOffer".into(),
        };
        cases.push(format!(
            "    {{\"name\": \"{name}\", \"valid\": false, \"reason\": \"{reason}\", {about},\n     \"signed_receipt\": \"{}\"}}",
            hex(&bytes)
        ));
    }
    check_vectors("receipt", &cases);
}

/// Prekeys of the Mac, for the phone.
fn batch(is_fallback: bool, keys: &[u8]) -> Vec<u8> {
    let keys = keys.iter().map(|n| public(*n)).collect();
    encode_prekeys(&UnsignedPrekeys { device: id(MAC), sender: id(PHONE), time: NOW, is_fallback, keys })
}
fn signed_batch(batch: &[u8], by: u8) -> Vec<u8> {
    encode_signed_prekeys(batch, &sign(by, &prekeys_to_sign(batch)))
}

#[test]
fn prekeys_match() {
    let read = |bytes: &[u8]| {
        let (batch, signature) = decode_signed_prekeys(bytes).map_err(|why| format!("{why:?}"))?;
        decode_prekeys(batch).map_err(|why| format!("{why:?}"))?;
        PrekeyBatch::read(batch, &signature, &public(MAC), id(PHONE)).map_err(|_| "BadSignature".to_string())
    };
    let about = format!("\"device_signing_key\": \"{}\", \"sender\": \"{}\"", hex(public(MAC).as_bytes()), hex(&id(PHONE).0));
    let mut cases = vec![];
    for (name, is_fallback, keys) in [("one-time prekeys", false, vec![40, 41]), ("fallback", true, vec![42])] {
        let bytes = signed_batch(&batch(is_fallback, &keys), MAC);
        let found = read(&bytes).unwrap();
        assert_eq!((found.is_fallback, found.time), (is_fallback, NOW));
        let list = |each: fn(&Prekey) -> String| found.prekeys.iter().map(|key| format!("\"{}\"", each(key))).collect::<Vec<_>>().join(", ");
        cases.push(format!(
            "    {{\"name\": \"{name}\", \"valid\": true, {about},\n     \"time\": {NOW}, \"is_fallback\": {is_fallback}, \"keys\": [{}],\n     \"ids\": [{}],\n     \"signed_batch\": \"{}\"}}",
            list(|key| hex(key.0.as_bytes())), list(|key| hex(&key.id().0)), hex(&bytes)
        ));
    }
    let good = batch(false, &[40, 41]);
    let mut newer = good.clone();
    newer[1] = 2;
    let whole = signed_batch(&good, MAC);
    for (name, bytes) in [
        ("newer version", signed_batch(&newer, MAC)),
        ("fallback with two keys", signed_batch(&batch(true, &[40, 41]), MAC)),
        ("no keys", signed_batch(&batch(false, &[]), MAC)),
        ("last byte missing", whole[..whole.len() - 1].to_vec()),
        ("signed by another device", signed_batch(&good, PHONE)),
        ("another batch's signature", encode_signed_prekeys(&good, &sign(MAC, &prekeys_to_sign(&batch(false, &[41, 40]))))),
    ] {
        let reason = read(&bytes).expect_err(name);
        cases.push(format!(
            "    {{\"name\": \"{name}\", \"valid\": false, \"reason\": \"{reason}\", {about},\n     \"signed_batch\": \"{}\"}}",
            hex(&bytes)
        ));
    }
    check_vectors("prekeys", &cases);
}

/// One request to a relay, and what the relay must say.
fn case(name: &str, header: (&str, String), method: &str, path: &str, body: &[u8], answer: &str) -> String {
    let (kind, value) = header;
    format!(
        "    {{\"name\": \"{name}\", \"answer\": \"{answer}\", \"method\": \"{method}\", \"path\": \"{path}\",\n     \"header\": \"{kind}\", \"value\": \"{value}\",\n     \"body\": \"{}\"}}",
        hex(body)
    )
}

/// `bound-relay`'s tests check that a relay gives these answers.
#[test]
fn relay_requests_match() {
    let log = log();
    let sent = send(1, 5, "Ünï.HEIC", Some(vec![0xff, 0xd8, 0xff]));
    let mut nonce = 0;
    // A request signed by this device's key, which is the Mac's or the phone's.
    let mut ask = |relay: &str, by: u8, signed_by: u8, method, path: &str, body: &[u8], time| {
        nonce += 1;
        let request = RelayRequest::new(relay, &log, id(by), (method, path.into(), body.to_vec()), time, &mut Counting(nonce));
        ("Bound-Request", request.header(&sign(signed_by, &request.to_sign())))
    };
    let edit = |header: &(&'static str, String), change: fn(&mut Vec<u8>)| {
        let mut bytes = read_header(&header.1).unwrap();
        change(&mut bytes);
        (header.0, write_header(&bytes))
    };
    let newer = |bytes: &mut Vec<u8>| bytes[1] = 2;
    let shorter = |bytes: &mut Vec<u8>| bytes.truncate(bytes.len() - 1);

    let invite = Invite { relay: RELAY.into(), code: [6; 16] };
    let registration = RelayRequest::registration(&invite, &log, id(PHONE), NOW, &mut Counting(200));
    let header = ("Bound-Request", registration.header(&sign(PHONE, &registration.to_sign())));
    let registered = case("registration", header, "POST", "/v1/identities", &registration.body, "ok");
    let mut cases = vec![registered.replacen("{", &format!("{{\"setup_code\": \"{}\",\n     ", write_relay_code(&invite)), 1)];

    let inbox = "/v1/inbox?after=0";
    let mut get = |name: &str, header, path: &str, answer: &str| cases.push(case(name, header, "GET", path, &[], answer));
    let first = ask(RELAY, PHONE, PHONE, "GET", inbox, &[], NOW);
    get("request", first.clone(), inbox, "ok");
    get("the same request again", first, inbox, "replayed");
    let other = ask(RELAY, PHONE, PHONE, "GET", inbox, &[], NOW);
    get("newer version", edit(&other, newer), inbox, "malformed");
    get("last byte missing", edit(&other, shorter), inbox, "malformed");
    get("for another path", other, "/v1/inbox?after=1", "unauthorized");
    get("signed by another device", ask(RELAY, PHONE, MAC, "GET", inbox, &[], NOW), inbox, "unauthorized");
    get("for another relay", ask("https://other.example", PHONE, PHONE, "GET", inbox, &[], NOW), inbox, "unauthorized");
    get("five minutes ago", ask(RELAY, PHONE, PHONE, "GET", inbox, &[], NOW - 300), inbox, "ok");
    get("a second older", ask(RELAY, PHONE, PHONE, "GET", inbox, &[], NOW - 301), inbox, "wrong_time");

    // Someone who lost every device asks for the log, and signs with the recovery key.
    let recovery = identity().recovery;
    let lookup = |relay: &str, time| {
        let (path, value) = recovery_request(&recovery, relay, 0, time).unwrap();
        (path, ("Bound-Request", value))
    };
    let (path, header) = lookup(RELAY, NOW);
    let hash = sha256(recovery.public().unwrap().signing_key.as_bytes());
    let by_device = write_header(&encode_recovery(NOW, &sign(PHONE, &recovery_to_sign(RELAY, &hash, 0, NOW))));
    get("recovery", header.clone(), &path, "ok");
    get("recovery in a newer version", edit(&header, newer), &path, "malformed");
    get("recovery whose last byte is missing", edit(&header, shorter), &path, "malformed");
    get("recovery signed by a device", ("Bound-Request", by_device), &path, "unauthorized");
    get("recovery from another entry on", header.clone(), &path.replace("from=0", "from=1"), "unauthorized");
    get("recovery at another relay", lookup("https://other.example", NOW).1, &path, "unauthorized");
    get("recovery a second too late", lookup(RELAY, NOW - 301).1, &path, "wrong_time");
    get("recovery of an unknown key", header, &path.replace(&hex(&hash), &hex(&[9; 32])), "not_found");

    let path = prekeys_path(id(MAC));
    let prekeys = batch(false, &[40, 41]);
    let (good, bad) = (signed_batch(&prekeys, MAC), signed_batch(&prekeys, PHONE));
    cases.push(case("prekeys", ask(RELAY, MAC, MAC, "PUT", &path, &good, NOW), "PUT", &path, &good, "ok"));
    cases.push(case("prekeys signed by another device", ask(RELAY, MAC, MAC, "PUT", &path, &bad, NOW), "PUT", &path, &bad, "unauthorized"));
    cases.push(case("another body", ask(RELAY, MAC, MAC, "PUT", &path, &bad, NOW), "PUT", &path, &good, "unauthorized"));

    let path = push_path(id(MAC));
    let mut push = |name: &str, by, method, token: &[u8], answer: &str| {
        let body = if method == "PUT" { encode_push_token(token) } else { vec![] };
        cases.push(case(name, ask(RELAY, by, by, method, &path, &body, NOW), method, &path, &body, answer));
    };
    push("push token", MAC, "PUT", &[7; 32], "ok");
    push("push token of 201 bytes", MAC, "PUT", &[7; 201], "malformed");
    push("push token for another device", PHONE, "PUT", &[7; 32], "forbidden");
    push("no more pushes, from another device", PHONE, "DELETE", &[], "forbidden");
    push("no more pushes", MAC, "DELETE", &[], "ok");

    let encoded = encode_offer(&sent.offer);
    let upload = |number, body: &[u8], by| {
        let part = PartToUpload::new(&sent.offer, number, body.len() as u64, sha256(body)).unwrap();
        (part.path(), ("Bound-Part", part.header(&sign(by, &part.to_sign()))))
    };
    let (path, header) = upload(1, &sent.chunks[0], PHONE);
    let mut put = |name: &str, header, path: &str, body: &[u8], answer: &str| cases.push(case(name, header, "PUT", path, body, answer));
    put("part of a newer version", edit(&header, newer), &path, &sent.chunks[0], "malformed");
    put("part whose last byte is missing", edit(&header, shorter), &path, &sent.chunks[0], "malformed");
    put("part with another number", header.clone(), &path.replace("parts/1", "parts/0"), &sent.chunks[0], "malformed");
    put("part signed by another device", upload(1, &sent.chunks[0], MAC).1, &path, &sent.chunks[0], "unauthorized");
    put("part 1", header, &path, &sent.chunks[0], "ok");
    let (path, header) = upload(0, &encoded, PHONE);
    put("part 0", header, &path, &encoded, "ok");

    let id_of = sent.offer.preamble.transfer;
    let claim = format!("{}/claim?for=background", transfer_path(id_of));
    let again = ask(RELAY, MAC, MAC, "POST", &claim, &[], NOW);
    let end = NOW + 86400;
    let fetch = |relay: &str, part, until, by| {
        let part = PartToFetch::new(relay, &log, id(MAC), id_of, part, until);
        (part.path(), ("Bound-Fetch", part.header(&sign(by, &part.to_sign()))))
    };
    let (path, header) = fetch(RELAY, 1, end, MAC);
    let mut get = |name: &str, header, path: &str, answer: &str| cases.push(case(name, header, "GET", path, &[], answer));
    get("download before the claim", header.clone(), &path, "conflict");
    cases.push(case("claim for the background", again, "POST", &claim, &[], "ok"));
    let mut get = |name: &str, header, path: &str, answer: &str| cases.push(case(name, header, "GET", path, &[], answer));
    get("download", header.clone(), &path, "ok");
    get("the same download again", header.clone(), &path, "ok");
    get("download of a newer version", edit(&header, newer), &path, "malformed");
    get("download whose last byte is missing", edit(&header, shorter), &path, "malformed");
    get("download of another part", header, &path.replace("parts/1", "parts/2"), "malformed");
    get("download of a part that isn't there", fetch(RELAY, 2, end, MAC).1, &path.replace("parts/1", "parts/2"), "not_found");
    get("download of the offer", fetch(RELAY, 0, end, MAC).1, &path.replace("parts/1", "parts/0"), "malformed");
    get("download signed by another device", fetch(RELAY, 1, end, PHONE).1, &path, "unauthorized");
    get("download from another relay", fetch("https://other.example", 1, end, MAC).1, &path, "unauthorized");
    get("download that's good for 24 hours and 5 minutes", fetch(RELAY, 1, end + 300, MAC).1, &path, "ok");
    get("download that's good for a second longer", fetch(RELAY, 1, end + 301, MAC).1, &path, "wrong_time");
    get("download that was good until a second ago", fetch(RELAY, 1, NOW - 1, MAC).1, &path, "conflict");

    let path = format!("{}/receipt", transfer_path(id_of));
    let receipt = write_receipt(&sent.offer, id(MAC), Outcome::Delivered, NOW).0;
    let [forged, right] = [PHONE, MAC].map(|by| encode_signed_receipt(&receipt, &sign(by, &receipt_to_sign(&receipt))));
    cases.push(case("receipt signed by the sender", ask(RELAY, MAC, MAC, "POST", &path, &forged, NOW), "POST", &path, &forged, "unauthorized"));
    cases.push(case("receipt", ask(RELAY, MAC, MAC, "POST", &path, &right, NOW), "POST", &path, &right, "ok"));
    let (path, header) = fetch(RELAY, 1, end, MAC);
    cases.push(case("download after the receipt", header, "GET", &path, &[], "gone"));

    // The owner deletes the identity. Only the admin key, which is two after the signing key, can do that.
    let mut nonce = 100;
    let mut delete = |name: &str, relay: &str, signed_by: u8, time, answer: &str| {
        nonce += 1;
        let deletion = Deletion::new(relay, &log, id(PHONE), time, &mut Counting(nonce));
        let header = ("Bound-Request", deletion.header(&sign(signed_by, &deletion.to_sign())));
        cases.push(case(name, header.clone(), "DELETE", &deletion.path, &[], answer));
        (header, deletion.path)
    };
    let (_, path) = delete("deletion signed by the signing key", RELAY, PHONE, NOW, "unauthorized");
    delete("deletion signed by another device", RELAY, MAC + 2, NOW, "unauthorized");
    delete("deletion at another relay", "https://other.example", PHONE + 2, NOW, "unauthorized");
    delete("deletion a second too late", RELAY, PHONE + 2, NOW - 301, "wrong_time");
    let (deletion, _) = delete("deletion", RELAY, PHONE + 2, NOW, "ok");
    let request = RelayRequest::new(RELAY, &log, id(PHONE), ("DELETE", path.clone(), vec![]), NOW, &mut Counting(120));
    let as_request = ("Bound-Request", request.header(&sign(PHONE + 2, &request.to_sign())));
    // Before the one that works.
    let place = cases.len() - 1;
    cases.insert(place, case("deletion signed like other requests", as_request, "DELETE", &path, &[], "unauthorized"));
    cases.push(case("the same deletion again", deletion, "DELETE", &path, &[], "unauthorized"));
    let request = RelayRequest::new(RELAY, &log, id(PHONE), ("GET", inbox.into(), vec![]), NOW, &mut Counting(121));
    let header = ("Bound-Request", request.header(&sign(PHONE, &request.to_sign())));
    cases.push(case("request after the deletion", header, "GET", inbox, &[], "unauthorized"));
    let (path, header) = lookup(RELAY, NOW);
    cases.push(case("recovery after the deletion", header, "GET", &path, &[], "not_found"));
    check_vectors("relay", &cases);
}
