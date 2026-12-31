//! From one device to another: offers, receipts, and who may send what.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::{UnsignedEntry, decode_offer, decode_receipt, encode_offer, encode_preamble, encode_signed_receipt};
use common::{device, name, public, rng, sign};
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};

const PHONE: u8 = 1;
const MAC: u8 = 4;
const TABLET: u8 = 7;
const NOW: u64 = 1_800_000_000;

fn id(first: u8) -> DeviceId {
    DeviceId::of(&public(first))
}
fn enroll(log: &mut IdentityLog, new: u8) {
    let change = Change::Enroll { device: device(new).with_sealed_name(vec![1; 40]), policy: Policy::UNRESTRICTED };
    let entry = UnsignedEntry::new(EntryContent { sequence: log.entries().len() as u64, previous: log.head(), claimed_time: 200, change });
    let signed = |n: u8| Signed { by: Signer::Device(id(n)), signature: sign(n + 2, entry.signed_bytes()) };
    let signatures = vec![signed(PHONE), signed(new)];
    log.append(entry.with_signatures(signatures)).unwrap();
}
fn finish(pending: PendingChange) -> IdentityLog {
    let signature = sign(PHONE + 2, pending.to_sign());
    pending.finish(signature).unwrap()
}
fn start() -> IdentityLog {
    let mut log = finish(NewIdentity::new(&device(PHONE), &name("Phone"), 100, &mut rng()).unwrap().pending);
    enroll(&mut log, MAC);
    enroll(&mut log, TABLET);
    log
}
fn info(size: usize) -> FileInfo {
    FileInfo { name: "Photo.heic".into(), media_type: "image/heic".into(), size: size as u64, thumbnail: Some(vec![1, 2]) }
}
fn prekey() -> PrekeySecret {
    NewPrekeys::fallback(id(MAC), id(PHONE), 1, &mut rng()).unwrap().secrets.remove(0)
}
/// From the phone to the Mac.
fn send(log: &IdentityLog, secret: &PrekeySecret, file: &[u8]) -> (Offer, Vec<Vec<u8>>) {
    let mut sealing = Sealing::new(log, id(PHONE), id(MAC), &secret.public().unwrap(), info(file.len()), NOW, &mut rng()).unwrap();
    assert!(sealing.to_sign().is_err(), "the hash isn't known yet");
    let chunks = file.chunks(CHUNK_BYTES as usize).map(|chunk| sealing.seal(chunk).unwrap()).collect();
    let signature = sign(PHONE, &sealing.to_sign().unwrap());
    (sealing.finish(&signature).unwrap(), chunks)
}
/// What the Mac's secure hardware would do.
fn open_outer(offer: &Offer) -> Vec<u8> {
    type Kem = DhP256HkdfSha256;
    let sealed = wrapped_for(offer, id(MAC)).unwrap().1;
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[MAC + 1; 32]).unwrap();
    let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(&sealed[..65]).unwrap();
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &share, WRAPPING_INFO).unwrap();
    receiver.open(&sealed[65..], &encode_preamble(&offer.preamble)).unwrap()
}

#[test]
fn a_file_arrives_and_the_sender_learns_it() {
    let (log, secret) = (start(), prekey());
    let file: Vec<u8> = (0..CHUNK_BYTES as usize + 9).map(|i| (i % 251) as u8).collect();
    let (offer, chunks) = send(&log, &secret, &file);
    assert_eq!(decode_offer(&encode_offer(&offer)), Ok(offer.clone()));
    assert_eq!(wrapped_for(&offer, id(MAC)).unwrap().0, secret.public().unwrap().id());
    assert!(wrapped_for(&offer, id(TABLET)).is_none());

    let opened = Opened::new(&log, &offer, &open_outer(&offer), &secret).unwrap();
    assert_eq!((opened.manifest.name.as_str(), opened.manifest.size), ("Photo.heic", file.len() as u64));
    let mut unsealing = opened.receive();
    assert!(unsealing.open(&chunks[1]).is_err());
    let mut arrived = unsealing.open(&chunks[0]).unwrap();
    assert!(!unsealing.is_genuine() && unsealing.next_chunk() == 1);
    arrived.extend(unsealing.open(&chunks[1]).unwrap());
    assert!(unsealing.is_genuine() && arrived == file);
    assert!(Opened::new(&log, &offer, &open_outer(&offer), &prekey()).is_err(), "another prekey");

    let (receipt, to_sign) = write_receipt(&offer, id(MAC), Outcome::Delivered, NOW);
    assert_eq!(to_sign, [b"bound/v1/transfer/receipt".as_slice(), &receipt].concat());
    let signed = encode_signed_receipt(&receipt, &sign(MAC, &to_sign));
    assert_eq!(read_receipt(&log, &offer, &signed).unwrap().outcome, Outcome::Delivered);
    // Not from another device, about another offer, or without a right signature.
    assert!(read_receipt(&log, &offer, &encode_signed_receipt(&receipt, &sign(PHONE, &to_sign))).is_err());
    assert!(read_receipt(&log, &send(&log, &secret, &file).0, &signed).is_err());
    let (receipt, to_sign) = write_receipt(&offer, id(TABLET), Outcome::Delivered, NOW);
    assert!(read_receipt(&log, &offer, &encode_signed_receipt(&receipt, &sign(TABLET, &to_sign))).is_err());
}

#[test]
fn receipts_have_one_encoding() {
    let offer = send(&start(), &prekey(), &[1]).0;
    let problems = [Problem::CannotOpen, Problem::Damaged, Problem::NoSpace].map(Outcome::Failed);
    for outcome in [Outcome::Delivered, Outcome::Declined].into_iter().chain(problems) {
        let (bytes, _) = write_receipt(&offer, id(MAC), outcome, NOW);
        let receipt = decode_receipt(&bytes).unwrap();
        assert_eq!((receipt.outcome, receipt.transfer, receipt.offer), (outcome, offer.preamble.transfer, offer_hash(&offer)));
        assert!(decode_receipt(&[&bytes[..], &[0]].concat()).is_err());
    }
}

#[test]
fn offers_are_answered_by_what_is_known() {
    let (log, me, from) = (start(), id(MAC), id(PHONE));
    let offer = send(&log, &prekey(), &[1]).0;
    let answer = |known| on_offer(&log, me, from, &offer, known, NOW);
    assert_eq!(answer(None), OnOffer::Open);
    assert_eq!(answer(Some(TransferState::Waiting)), OnOffer::KeepAsking);
    assert_eq!(answer(Some(TransferState::Accepted)), OnOffer::Accept);
    assert_eq!(answer(Some(TransferState::Failed(Problem::NoSpace))), OnOffer::Open);
    assert_eq!(answer(Some(TransferState::Expired)), OnOffer::Ignore);
    // Passed on by another device, or not for this one.
    assert_eq!(on_offer(&log, me, id(TABLET), &offer, None, NOW), OnOffer::Ignore);
    assert_eq!(on_offer(&log, id(TABLET), from, &offer, None, NOW), OnOffer::Ignore);
    // Too late, but a receipt is always repeated.
    let later = NOW + 301;
    assert_eq!(on_offer(&log, me, from, &offer, None, NOW + 300), OnOffer::Open);
    assert_eq!(on_offer(&log, me, from, &offer, None, later), OnOffer::Ignore);
    assert_eq!(on_offer(&log, me, from, &offer, Some(TransferState::Delivered), later), OnOffer::Repeat);
}

#[test]
fn both_sides_follow_the_policy_and_removals() {
    let log = start();
    let secret = prekey();
    let try_sending =
        |log: &IdentityLog| Sealing::new(log, id(PHONE), id(MAC), &secret.public().unwrap(), info(1), NOW, &mut rng()).map(|_| ()).err();
    assert_eq!(try_sending(&log), None);
    let offer = send(&log, &secret, &[1]).0;
    let no_receiving = Policy { may_receive: false, ..Policy::UNRESTRICTED };
    let changed = [
        finish(set_policy(&log, id(PHONE), id(MAC), no_receiving, 300)),
        finish(remove_device(&log, id(PHONE), id(MAC), 300, &mut rng()).unwrap().0),
    ];
    for log in changed {
        assert_eq!(try_sending(&log), Some(CannotSend::NotAllowed));
        assert_eq!(on_offer(&log, id(MAC), id(PHONE), &offer, None, NOW), OnOffer::Ignore);
    }
    let no_sending = Policy { may_send: false, ..Policy::UNRESTRICTED };
    let log = finish(set_policy(&log, id(PHONE), id(TABLET), no_sending, 300));
    let to_phone = Sealing::new(&log, id(TABLET), id(PHONE), &secret.public().unwrap(), info(1), NOW, &mut rng());
    assert!(matches!(to_phone, Err(CannotSend::NotAllowed)));
}

#[test]
fn names_are_made_safe() {
    for (given, safe) in [
        ("Photo.heic", "Photo.heic"),
        ("../../etc/passwd", "_.._etc_passwd"),
        ("C:\\Windows\\a.txt", "C__Windows_a.txt"),
        (".hidden", "hidden"),
        ("..", "File"),
        ("", "File"),
        (" . ", "File"),
        ("a\0b\nc.txt", "a_b_c.txt"),
        ("photo\u{202E}gpj.exe", "photogpj.exe"),
        ("CON.txt", "_CON.txt"),
        ("com1", "_com1"),
        ("Console.txt", "Console.txt"),
        ("trailing. . ", "trailing"),
        ("👩\u{200D}💻 Ünï.pdf", "👩\u{200D}💻 Ünï.pdf"),
        ("می\u{200C}خواهم.pdf", "می\u{200C}خواهم.pdf"),
    ] {
        assert_eq!(safe_file_name(given), safe, "{given:?}");
    }
    // Whatever draws as nothing can't push the real extension out of sight.
    for blank in ['\u{3164}', '\u{2800}', '\u{AD}', '\u{115F}', '\u{200D}', '\u{200C}', '\u{FE0F}', '\u{E0020}', '\u{A0}'] {
        let given = format!("Holiday.jpg{}.command", blank.to_string().repeat(40));
        let safe = if blank == '\u{FE0F}' { "Holiday.jpg\u{FE0F}.command" } else { "Holiday.jpg.command" };
        assert_eq!(safe_file_name(&given), safe, "{blank:?}");
    }
    let long = safe_file_name(&format!("{}.heic", "ü".repeat(400)));
    assert!(long.len() <= 200 && long.ends_with("ü.heic"));
    assert!(safe_file_name(&"x".repeat(1024)).len() <= 200);
    assert_eq!(numbered_file_name("a.tar.gz", 1), "a.tar.gz");
    assert_eq!(numbered_file_name("Photo.heic", 2), "Photo (2).heic");
    assert_eq!(numbered_file_name("README", 3), "README (3)");
}

/// Sam sends to Ana, who has a phone and a tablet. The Mac may not receive.
#[test]
fn a_file_for_a_person_goes_to_every_device_that_can_open_it() {
    use std::collections::BTreeMap;
    let (sam, mut ana) = (common::log_of(&[31, 34], 9), start());
    let policy = Policy { may_receive: false, ..Policy::UNRESTRICTED };
    let limit = |log: &mut IdentityLog, by: u8, device: u8, policy| common::append(log, Change::SetPolicy { device: id(device), policy }, &[by]);
    limit(&mut ana, PHONE, MAC, policy);
    let drop = DropId([7; 32]);
    let secret = prekey();
    let some = |devices: &[u8]| -> BTreeMap<DeviceId, Prekey> { devices.iter().map(|one| (id(*one), secret.public().unwrap())).collect() };
    let start = |sam: &IdentityLog, by: u8, ana: &IdentityLog, devices: &[u8]| {
        Sealing::for_person(sam, id(by), (drop, ana), &some(devices), info(1), NOW, &mut rng()).map(|sealing| (sealing.transfer(), sealing))
    };
    let mut sealing = start(&sam, 31, &ana, &[PHONE, MAC, TABLET, 99]).unwrap().1;
    sealing.seal(&[1]).unwrap();
    let signature = sign(31, &sealing.to_sign().unwrap());
    let offer = sealing.finish(&signature).unwrap();
    let mut expected = vec![id(PHONE), id(TABLET)];
    expected.sort();
    assert_eq!(offer.keys.iter().map(|key| key.device).collect::<Vec<_>>(), expected);
    assert_eq!(bound_wire::decode_person_offer(&encode_offer(&offer)), Ok(offer.clone()));
    assert_eq!(on_offer(&ana, id(PHONE), id(31), &offer, None, NOW), OnOffer::Ignore, "it isn't from an own device");

    // A receipt by any of her devices is checked against her log.
    let (receipt, to_sign) = write_receipt(&offer, id(TABLET), Outcome::Delivered, NOW);
    let signed = encode_signed_receipt(&receipt, &sign(TABLET, &to_sign));
    assert!(read_receipt(&ana, &offer, &signed).is_ok() && read_receipt(&sam, &offer, &signed).is_err());

    let refused = |result: Result<(TransferId, Sealing), CannotSend>| result.err().unwrap();
    assert_eq!(refused(start(&sam, 31, &ana, &[MAC, 99])), CannotSend::NoPrekeys);
    assert_eq!(refused(start(&sam, 99, &ana, &[PHONE])), CannotSend::NotAllowed);
    assert_eq!(refused(start(&ana, PHONE, &ana, &[PHONE])), CannotSend::NotAllowed, "to herself");
    let mut limited = sam.clone();
    limit(&mut limited, 31, 34, Policy { may_send: false, ..Policy::UNRESTRICTED });
    assert_eq!(refused(start(&limited, 34, &ana, &[PHONE])), CannotSend::NotAllowed);
}
