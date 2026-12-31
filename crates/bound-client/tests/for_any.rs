//! A file for any of the owner's devices.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeMap;

use bound_client::*;
use bound_domain::*;
use bound_wire::*;
use common::{Counting, id, log_of, public, rng, sign};
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};

const PHONE: u8 = 1;
const MAC: u8 = 4;
const TABLET: u8 = 7;
const LAPTOP: u8 = 11;
const NOW: u64 = 1_800_000_000;

/// Each device has its own prekey for the phone.
fn prekey(device: u8) -> PrekeySecret {
    PrekeySecret::new(&mut Counting(device))
}
fn prekeys(devices: &[u8]) -> BTreeMap<DeviceId, Prekey> {
    devices.iter().map(|one| (id(*one), prekey(*one).public().unwrap())).collect()
}
fn owner() -> IdentityLog {
    log_of(&[PHONE, MAC, TABLET, LAPTOP], 9)
}
fn limit(log: &mut IdentityLog, device: u8, policy: Policy) {
    common::append(log, Change::SetPolicy { device: id(device), policy }, &[PHONE]);
}
fn try_sending(log: &IdentityLog, by: u8, to: &[u8]) -> Result<Sealing, CannotSend> {
    let file = FileInfo { name: "Photo.heic".into(), media_type: "image/heic".into(), size: 3, thumbnail: None };
    Sealing::for_any(log, id(by), &prekeys(to), file, NOW, &mut rng())
}
fn send(log: &IdentityLog, to: &[u8]) -> (Offer, Vec<u8>) {
    let mut sealing = try_sending(log, PHONE, to).unwrap();
    let chunk = sealing.seal(&[1, 2, 3]).unwrap();
    let signature = sign(PHONE, &sealing.to_sign().unwrap());
    (sealing.finish(&signature).unwrap(), chunk)
}
/// Opens the offer with a device's own keys. Its agreement key is the one after its signing key.
fn open(log: &IdentityLog, offer: &Offer, device: u8) -> Option<Opened> {
    type Kem = DhP256HkdfSha256;
    let (_, sealed) = wrapped_for(offer, id(device))?;
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[device + 1; 32]).unwrap();
    let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(&sealed[..65]).unwrap();
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &share, WRAPPING_INFO).unwrap();
    let inner = receiver.open(&sealed[65..], &wrapping_context(offer)).ok()?;
    Opened::new(log, offer, &inner, &prekey(device)).ok()
}
fn devices(offer: &Offer) -> Vec<DeviceId> {
    offer.keys.iter().map(|key| key.device).collect()
}
fn sorted(devices: &[u8]) -> Vec<DeviceId> {
    let mut ids: Vec<_> = devices.iter().map(|one| id(*one)).collect();
    ids.sort();
    ids
}

#[test]
fn every_other_device_opens_the_same_file_with_its_own_key() {
    let log = owner();
    let (offer, chunk) = send(&log, &[MAC, TABLET, LAPTOP]);
    assert_eq!(devices(&offer), sorted(&[MAC, TABLET, LAPTOP]));
    for device in [MAC, TABLET, LAPTOP] {
        assert_eq!(on_offer(&log, id(device), id(PHONE), &offer, None, NOW), OnOffer::Open);
        assert_eq!(wrapped_for(&offer, id(device)).unwrap().0, prekey(device).public().unwrap().id());
        let opened = open(&log, &offer, device).unwrap();
        assert_eq!(opened.manifest.name, "Photo.heic");
        let mut file = opened.receive();
        assert_eq!(file.open(&chunk).unwrap(), [1, 2, 3]);
        assert!(file.is_genuine());
        let (receipt, to_sign) = write_receipt(&offer, id(device), Outcome::Delivered, NOW);
        let signed = encode_signed_receipt(&receipt, &sign(device, &to_sign));
        assert_eq!(read_receipt(&log, &offer, &signed).unwrap().device, id(device), "the sender learns who has it");
    }
    assert_eq!(on_offer(&log, id(MAC), id(TABLET), &offer, None, NOW), OnOffer::Ignore, "passed on by another device");
    assert!(open(&log, &offer, PHONE).is_none(), "the sender itself needs none");
}

#[test]
fn a_device_that_cannot_get_it_is_left_out() {
    let mut log = owner();
    assert_eq!(any_receivers(&log, id(PHONE)).collect::<Vec<_>>(), sorted(&[MAC, TABLET, LAPTOP]));
    limit(&mut log, MAC, Policy { may_receive: false, ..Policy::UNRESTRICTED });
    // Its own prekeys, and those of a device that isn't the owner's, don't count either.
    assert_eq!(devices(&send(&log, &[PHONE, MAC, TABLET, LAPTOP, 99]).0), sorted(&[TABLET, LAPTOP]));
    assert_eq!(devices(&send(&log, &[MAC, TABLET]).0), sorted(&[TABLET]), "the laptop left no prekeys");
    assert_eq!(any_receivers(&log, id(PHONE)).collect::<Vec<_>>(), sorted(&[TABLET, LAPTOP]));
    common::remove(&mut log, PHONE, LAPTOP);
    assert_eq!(devices(&send(&log, &[MAC, TABLET, LAPTOP]).0), sorted(&[TABLET]));

    let refused = |log: &IdentityLog, by, to: &[u8]| try_sending(log, by, to).map(|_| ()).unwrap_err();
    assert_eq!(refused(&log, PHONE, &[]), CannotSend::NoPrekeys);
    assert_eq!(refused(&log, PHONE, &[MAC, LAPTOP]), CannotSend::NoPrekeys);
    assert_eq!(refused(&log, LAPTOP, &[TABLET]), CannotSend::NotAllowed, "it was removed");
    limit(&mut log, TABLET, Policy { may_send: false, ..Policy::UNRESTRICTED });
    assert_eq!(refused(&log, TABLET, &[PHONE]), CannotSend::NotAllowed);
    limit(&mut log, TABLET, Policy { may_receive: false, ..Policy::UNRESTRICTED });
    assert_eq!(refused(&log, PHONE, &[MAC, TABLET]), CannotSend::NotAllowed, "nobody is left");
}

#[test]
fn devices_that_come_or_go_later_do_not_get_it() {
    let mut log = log_of(&[PHONE, MAC, TABLET], 9);
    let offer = send(&log, &[MAC, TABLET]).0;
    common::add_device(&mut log, PHONE, LAPTOP);
    assert!(wrapped_for(&offer, id(LAPTOP)).is_none() && open(&log, &offer, LAPTOP).is_none());
    assert_eq!(on_offer(&log, id(LAPTOP), id(PHONE), &offer, None, NOW), OnOffer::Ignore, "it doesn't show it");
    common::remove(&mut log, PHONE, TABLET);
    assert_eq!(on_offer(&log, id(TABLET), id(PHONE), &offer, None, NOW), OnOffer::Ignore);
    let (receipt, to_sign) = write_receipt(&offer, id(TABLET), Outcome::Declined, NOW);
    let signed = encode_signed_receipt(&receipt, &sign(TABLET, &to_sign));
    assert_eq!(read_receipt(&log, &offer, &signed), Err(Refused), "a removed device can't end it");
    assert_eq!(on_offer(&log, id(MAC), id(PHONE), &offer, None, NOW), OnOffer::Open);
}

#[test]
fn the_version_says_so_and_not_the_number_of_keys() {
    let log = owner();
    let offer = send(&log, &[MAC]).0;
    assert_eq!(offer.keys.len(), 1);
    assert_eq!(offer.preamble.sender, Sender::ForAny(id(PHONE)));
    let bytes = encode_offer(&offer);
    assert_eq!(decode_offer_for_any(&bytes), Ok(offer.clone()));
    assert_eq!(decode_offer(&bytes), Err(Malformed::UnknownVersion));
    assert_eq!(decode_person_offer(&bytes), Err(Malformed::UnknownVersion));

    // Whoever can open it can lock its key again as if it were for one device, but can't sign that.
    let mut as_own = offer;
    as_own.preamble.sender = id(PHONE).into();
    assert_eq!(decode_offer_for_any(&encode_offer(&as_own)), Err(Malformed::UnknownVersion));
    assert!(open(&log, &as_own, MAC).is_none());
}

#[test]
fn a_part_says_that_it_is_for_any_device() {
    let offer = send(&owner(), &[MAC, TABLET]).0;
    let part = PartToUpload::new(&offer, 1, offer.preamble.payload_bytes, [4; 32]).unwrap();
    let header = read_header(&part.header(&sign(PHONE, &part.to_sign()))).unwrap();
    let (uploaded, signature) = decode_part_for_any(&header).unwrap();
    assert_eq!(uploaded.preamble, offer.preamble);
    assert!(is_signed_by(&public(PHONE), &part_to_sign(&uploaded), &signature));
    assert!(decode_upload_part(&header).is_err() && decode_person_part(&header).is_err());
}
